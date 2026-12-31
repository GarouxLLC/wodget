# Language and UI model

[Guide index](README.md) · [Security model](security.md) · [Build workflow](building.md)

For WASM embeds, [offline standard packages](../functional-package-decisions.md#p2-offline-standard-packages)
explains how to select `use std/markdown;`, `use std/charts;` or both, pin
each package in a manifest and grant a specific query to an actor. The
[editor and Sankey examples](../standard-package-examples.md) show how to
build the apps and register the local modules.

Use `let needle = lower_ascii(query) in ...` for an expression-local value
and `row with { stage: "Won" }` for a shallow copy. See the
[functional language guide](../functional-language.md) for scope, checked
money and calendar operations, bounded text, option chaining, list expansion
and stable grouping. Named callback shorthand, pipelines and destructuring
remain [trials](../functional-package-decisions.md#f2-syntax-trials).

For a first introduction, start with [Hello World](hello-world.md) and the
[language tour](language-tour.md). This chapter explains the detailed abstractions.
Snippets are fragments in the
stated context, not separate runnable applications with omitted policies. The
[tutorial](tutorial.md) supplies a complete source/module/policy combination.

## 1. Files, declarations and lexical scope

An entry file has one `app "Title" { ... }` declaration. Library files have one
`module { ... }`. Declarations use semicolons and explicit braces. Line comments
use `//`; view blocks are strict template syntax, not arbitrary HTML documents.

Apps can declare schemas, functions, components, behaviors, queries, styles,
shared data, capabilities and actors. Libraries export reusable definitions but
cannot declare actors, shared stores, capability grants or app layouts. Imports
resolve statically before ordinary type/effect checking.

Identifiers are lexical and may contain hyphens. Write `remaining - 1` with
spaces: `remaining-1` can be a single identifier. Use `fmt` rather than inventing
project-specific spacing rules. A string uses JSON escapes; a static HTML
attribute uses HTML entities such as `&quot;`.

## 2. Strong types and bounded values

Types describe closed values. There is no author-visible `any`, arbitrary object
property access, unchecked cast, implicit text-to-number conversion or dynamic
function/capability lookup. The compiler resolves expressions to typed IR, and the
host validates values arriving across browser/provider boundaries.

| Type | Meaning |
| --- | --- |
| `text` | Well-formed bounded Unicode text; ordinary text has a 4096 UTF-8-byte limit. |
| `number` | Finite binary floating-point number; use exact named types for money and wide integers. |
| `bool` | Boolean. |
| `list<T>` | Homogeneous bounded collection. |
| `option<T>` | Optional value; `null` means absence. It does not mean an omitted record field. |
| Named record | Nominal closed set of required fields. |
| Tagged union | Nominal closed alternatives, with exhaustive matching. |
| Named scalar | UUID, exact integer/decimal, bounded text, date, instant or enum with declared constraints. |
| `patch<T>` | Presence-aware field updates for an admitted record. |
| `form<T>`, `submission<T>`, `issue<T>` | Local form coordination and validation values. |
| `outcome<T>`, `snapshot<T>`, `query_entry<T>` | Closed operation/resource lifecycle values. |

Context can supply the type of an empty list or literal record. A `T` can be
assigned where `option<T>` is expected; the declared optional type is retained.
This is a defined assignability rule, not general coercion. Provider-neutral
contracts reject adjacent nested options, which cannot preserve distinct absence
layers in the current actor-value representation; use a tagged union when those
states need to be distinguished.
Records with identical fields but different declarations are different types.

Within an app or library:

```wodget
type Id = uuid;
type Money = decimal { precision: 18; scale: 2; };
record Company { id: Id; name: text; revenue: option<Money>; }
union Selection { Empty; CompanySelected(Company); }
fn company_title(company: Company) -> text = company.name;
```

In an actor, literal initializers are contextual:

```wodget
state selected: option<Company> = null;
state choice: Selection = {tag: "Empty", value: null};
state amount: Money = "12.50";
```

Expressions use named constructors such as
`Company { id: id, name: name, revenue: null }` and
`Selection::CompanySelected(company)`. `Selection::Empty()` constructs a unit
variant. `match (choice)` handles each variant with a named arm or a default arm.
Payload bindings exist only within their arm. Record fields cannot be omitted or
spread from arbitrary objects.

```wodget
fn display(selection: Selection) -> text = match (selection) {
  CompanySelected(company) => company.name;
  _ => "Nothing selected";
};
```

These rules apply equally to expression and statement matches, including options
(`Some`/`None`), tagged unions, resource snapshots, settled outcomes and provider
result unions:

- `_` is reserved for a default arm and cannot be declared as a union variant,
  including in provider contracts. At least one named arm is required.
- There may be one default arm, and it must be last. Named variants must exist,
  cannot repeat, and require a binding exactly when that variant has a payload.
- Without a default, every variant must occur exactly once. A bare `_` handles
  all remaining variants and binds nothing, whether or not they carry payloads.
- `_(e)` binds the payload only if every remaining variant has a payload of one
  identical type. Assignability or structurally similar records is insufficient.
  A default covering no variants cannot infer a binding type; use bare `_` there.
- A bare default after complete named coverage compiles with the
  `MATCH_UNREACHABLE` warning. It is retained, and its body is still checked.
- Expression arms, including the default, must return the same type. This does
  not add contextual typing for `[]` or `null`.

For a provider result whose error variants all carry `Problem`,
`match (reply) { Status200(page) => page.total; _(e) => e.status; }`
can replace many identical error arms. The default remains one AST/IR arm (one
match branch in `app.wir`, or one JavaScript `default:` case in the legacy JS
target); it is not expanded per status. Flow checking
conservatively treats a default-bound payload as depending on the whole
scrutinee, losing payload field/variant precision while retaining tag control
dependencies.

Named scalars retain exact domains. `Money(raw_text)` returns `option<Money>`;
`Money::literal("12.50")` checks a literal. `checked_add(a, b)` reports overflow
through an optional result, and `compare(a, b)` compares exact values without
converting them to floating point.

### Explicit type conversions (Tiers 1–3)

External providers and wire schemas often expose named scalars such as `Int32`,
`Int64`, `Money`, `NoteBody`, `Day`, `Moment`, or `Payload` (`json`). Because
Wodget never performs implicit coercion or unchecked casts, use the deterministic
Tier 1–3 conversions to bridge between native primitives (`number`, `text`,
`bool`) and named scalars across both the WebAssembly and Classic JS targets.

#### Tier 1: Primitives and exact numeric scalars

- **Strict primitive parsing and truncation:**
  - `number(t)` parses `text` or a named text scalar using the strict finite JSON
    number grammar (`-0` normalizes to `0`), returning `option<number>`.
    `number(n)` on a `number` is the identity.
  - `bool(t)` parses `"true"` or `"false"` (from `text` or named text) into
    `option<bool>`.
  - `trunc(n)` truncates a finite `number` toward zero (`-0` normalizes to `0`).
- **Exact vs. approximate scalar-to-`number`:**
  - `number(x)` is infallible only when the source is guaranteed lossless in
    IEEE-754 binary64: `integer` scalars with `bits <= 32` (such as `Int32`) or
    scale-0 `decimal` scalars with `precision <= 15`.
  - Calling `number(x)` on a 64-bit integer (`Int64`) or scaled/wide decimal
    (`Money`) is a compile-time `TYPE` error. Choose explicitly between:
    - `exact_number(x) -> option<number>`, which succeeds only if the value is
      representable without rounding: integers and integer-valued decimals must
      satisfy the exact IEEE-754 safe-integer bound (`|n| <= 2^53 - 1`), and
      fractional decimals must be exact dyadic rationals (such as `0.25`)
      representable in binary64, and
    - `approx_number(x) -> number`, which converts using IEEE-754
      round-to-nearest-even. Decimals passed to `approx_number` must satisfy
      `precision - scale <= 308` at compile time, guaranteeing a finite
      binary64 result without overflow to `Infinity`.
- **Constructing and widening numeric scalars:**
  - `Int32(n)` converts a finite integral `number` to `option<Int32>` (for
    64-bit integer targets, `|n| <= 2^53 - 1` is also required).
  - Integer-to-integer `DstInt(src)` is infallible when the target range covers
    the source (e.g., `Int32(i8) -> Int32`) and returns `option<DstInt>` when
    narrowing or changing signedness (e.g., `Int8(i32) -> option<Int8>`).
  - Integer-to-decimal `Dec(src)` is infallible when
    `dst_precision - dst_scale >= int_max_digits(src)` and returns `option<Dec>`
    otherwise.
  - Decimal widening `BigMoney(m)` is infallible when `dst_scale >= src_scale`
    and `dst_precision - dst_scale >= src_precision - src_scale`. Narrowing or
    rescaling a decimal requires `rescale`.
- **Explicit rounding (`Rounding`):** Conversions that can discard fractional
  precision take an explicit `Rounding` value (`"half_even"`, `"half_up"`,
  `"down"`, or `"exact"`):
  - `Money::from_number(n, rounding) -> option<Money>` (exact binary64 expansion
    rounded directly to target scale)
  - `Money::rescale(other_dec, rounding) -> option<Money>`
  - `Int32::from_decimal(money, rounding) -> option<Int32>`

#### Tier 2: Lenient parsing, formatting, safe text narrowing, and dates/instants

- **Lenient human-input parsing:** Unlike strict canonical `Int32(s)` /
  `Money(s)`, associated `parse` methods trim ASCII whitespace, allow leading
  `+`/`-` and leading zeros, and normalize `-0`:
  - `Int32::parse(s) -> option<Int32>`
  - `Money::parse(s) -> option<Money>` (pads shorter/omitted fractions; rejects
    excess fractional digits)
  - `Money::parse_rounded(s, rounding) -> option<Money>` (rounds excess
    fractional digits under `rounding`)
- **Fixed-point and UIX-13 number formatting:**
  - `to_fixed(n, digits) -> option<text>` renders a finite `number` with
    `0..=20` fractional digits using `half_even` rounding.
  - `format_number(n, DecimalFormat { ... }) -> text` (`web-uix-1` only) formats
    a native `number` directly using UIX-13 `DecimalFormat` options (avoiding
    double rounding and folding constant calls at compile time).
- **Safe text narrowing:** `text(x)` converts `text`, `number`, `bool`, or any
  named scalar to ordinary `text` (`4096` UTF-8 bytes) and rejects at runtime
  if a large scalar (such as `NoteBody`) exceeds that bound. Use
  `try_text(x) -> option<text>` to return `null` instead when the UTF-8 length
  exceeds `4096` bytes.
- **Dates and instants:**
  - `epoch_ms(moment) -> number` returns Unix epoch milliseconds (flooring
    sub-millisecond digits); `Moment::from_epoch_ms(ms) -> option<Moment>`
    accepts `number` or a 64-bit integer scalar within years `0001..=9999`.
  - UTC conversions: `Day::from_instant_utc(moment) -> Day` and
    `Moment::from_date_utc(day) -> Moment`.
  - Zone-aware conversions (`web-uix-1`, over pinned `Zone` transition tables):
    `Day::from_instant(moment, zone) -> option<Day>` and
    `Moment::from_date(day, zone) -> option<Moment>` (matching `Date::from_instant(ts, zone) -> option<Date>`
    and `Instant::from_date(d, zone) -> option<Instant>`). Fixed offsets
    (`"utc"` and `[+-]HH:MM`) operate across the full `0001..=9999` calendar
    range and return `null` on year `0000`/`10000` overflow. IANA policy zones
    operate over the pinned transition window (`1900-01-01..2101-01-01`),
    returning `null` outside that window or when local midnight falls in a DST
    spring-forward gap, and selecting the earlier UTC instant on a DST
    fall-back overlap.
  - Calendar parts: `date_parts(day) -> DateParts` returns
    `{ year: number, month: number, day: number, weekday: number }` with ISO
    weekday `1` (Monday) through `7` (Sunday); `Day::from_parts(y, m, d)`
    returns `option<Day>`.

#### Tier 3: Radix, Unicode code points, and typed JSON

- **Radix integers (`2`, `8`, `10`, `16`):**
  - `Int32::parse_radix(s, radix) -> option<Int32>` parses strict digits with an
    optional leading `-` (no `0x`/`0b` prefix or whitespace).
  - `format_radix(x, radix) -> option<text>` formats a finite safe-integer
    `number` or any integer scalar in base `2`, `8`, `10`, or `16` (lowercase
    hex).
- **Unicode scalar values:** `code_point_at(s, idx) -> option<number>` returns
  the Unicode scalar value at 0-based scalar index `idx`;
  `from_code_point(cp) -> option<text>` converts `0..=0x10FFFF` (rejecting
  surrogates `0xD800..=0xDFFF`) to 1-character `text`.
- **Typed JSON (JSON-wire subset):**
  - `decode_json::<T>(payload) -> option<T>` parses a `json` scalar against an
    explicit target type `T` in the **JSON-wire subset** (closed wire
    primitives, non-table named scalars, lists, options, records, unions, and
    patches), rejecting top-level `option<T>`.
  - `Payload::encode(value) -> option<Payload>` (i.e., `Json::encode`) encodes
    any value in the **JSON-wire subset** (including top-level `option<T>`)
    into a validated `json` scalar.
  - Both operations exclude `Zone`, `CurrencyCode`, `Document`, `DocText`,
    `DocumentValue`, `Anchor`, `ElementRef`, `Asset`,
    `Form`/`Submission`/`Issue`/`Flags`, and
    `Outcome`/`Snapshot`/`QueryEntry` at compile time. Abstract generic
    `T: Wire` parameters are checked against the JSON-wire subset at
    monomorphization, so valid `Wire` types outside the JSON-wire subset (such
    as `document` or `outcome<T>`) are rejected at instantiation.

```wodget
type Int32 = integer { bits: 32; signed: true; };
type Int64 = integer { bits: 64; signed: true; };
type Money = decimal { precision: 18; scale: 2; };
type NoteBody = text { max_utf8_bytes: 16384; };
type Day = date;
type Moment = instant;
type Payload = json;
record LineItem { count: Int32; total: Money; }

// Exact vs. approximate, explicit rounding, lenient parsing, and safe narrowing:
fn example_amount(count: Int32, wide: Int64, rate: number, raw: text, body: NoteBody) -> option<Money> =
  Money::from_number(number(count) * rate, Rounding::literal("half_even"));

// In an actor or pure helper:
// exact_number(wide) -> option<number>; approx_number(wide) -> number
// Int32::parse(" +0042 ") -> option<Int32>; Money::parse(" 12.5 ") -> option<Money>
// try_text(body) -> option<text>
// Day::from_instant_utc(moment) -> Day; Day::from_instant(moment, zone) -> option<Day>; date_parts(day).weekday -> number
// decode_json::<LineItem>(payload) -> option<LineItem>; Payload::encode(item) -> option<Payload>
```

**Fallback precedence:** All new conversion function names (`exact_number`,
`approx_number`, `trunc`, `to_fixed`, `format_number`, `try_text`, `epoch_ms`,
`date_parts`, `format_radix`, `code_point_at`, `from_code_point`,
`decode_json`) are non-reserving, so existing author-declared `fn` definitions
with those names keep precedence. Likewise, `DateParts` (across profiles) and
`Rounding` (in `web-legacy`, where UIX-13 formatting types are not otherwise
registered) are non-reserving fallback built-in types: if an app declares its
own `DateParts` or `Rounding` type, the author's declaration wins.

`length(text)` and `substring` use Unicode scalar values, not grapheme clusters.
An empty separator in `split("😀", "")` produces one emoji value. Combining marks
and joined emoji can still contain several scalars. No locale collation or
grapheme editing abstraction is implied.

## 3. Actors, local state and derived values

An actor is the authority owner. It requests approved shared reads and capabilities
and holds local state, resources, actions and a view. Actor names are stable
application identities; they are not user authentication claims.

Inside an actor:

```wodget
state query: text = "";
derive normalized: text = lower_ascii(trim(query));
derive can_search: bool = length(normalized) >= 2;
action change(value: text) { set query = value; }
```

`derive` is read-only and its type is declared. Computations may refer forward to other derives, but cycles
and excessive dependency expansion reject. Binding an input to a derive rejects.
Evaluation is pure; a derive cannot fetch data or mutate state.

`set path = expression;` replaces admitted local state. A fresh update explicitly
reads the value at the time that statement executes:

```wodget
update messages using current => append(current, accepted_message);
```

Use this for an accepted async completion that should transform the latest local
collection. Ordinary reads elsewhere in the action still capture freshness
dependencies. One update is not a transaction across statements, actors or servers.
See [the tutorial](tutorial.md) for shared stores and updates.

## 4. Pure logic and collections

Functions have explicit typed parameters, a result type and an expression body:

```wodget
fn display_name(first: text, last: text) -> text = first + " " + last;
fn twice(value: number) -> number = value * 2;
```

They cannot implicitly capture actor state, resources or capability authority.
Pass values explicitly. Calls may be lowered/inlined, so observable function
identity or a precise evaluation count is not a source-language guarantee.
Recursive call cycles reject; unused definitions are checked too.

Collections compose with pure operations such as `map`, `filter`, `find`, `any`,
`all`, `append`, `reverse`, `take`, `drop`, `item_at`, `map_indexed`, `zip_with`,
`take_while`, `drop_while`, `chunk`, `flatten`, `sort_by`, `distinct_by`, `fold` and `join`:

```wodget
derive visible: list<Company> = filter(companies, company => contains(company.name, query));
derive titles: list<text> = map(visible, company => company_title(company));
derive summary: text = join(titles, "\n");
derive title_characters: number = fold(titles, 0, (total, title) => total + length(title));
```

`fold(items, initial, (acc, item) => body)` visits the list left to right. Its
result type is the initial value's type, and every step must return an assignable
value within that type's limits. Empty input returns the initial value. Give an
empty-list initial value a type through a parameter, state or typed function
result. The two distinct callback names cannot shadow lexical values and are
visible only in the body. `map_indexed` and `zip_with` also bind two names.
`join(items, separator)` combines plain or named text elements with a plain text
separator and preserves the element type. Empty input returns `""`.
Both reject inputs longer than 1,000; fold permits 100,000 body evaluations
including nested folds under one outermost invocation. Overflow rejects with
`VALUE_REJECTED`, never truncates. These limits are not a latency guarantee.


Write an inline callback such as `map(xs, x => trim(x))`. Passing a function
name alone fails type checking. This example intentionally fails.

```wodget reject=TYPE
fn incorrect(xs: list<text>) -> list<text> = map(xs, trim);
```

Hyphens are legal in names. Write `n - 1` for subtraction. The following
example tries to read an undeclared name and intentionally fails.

```wodget reject=UNKNOWN_STATE
fn previous(n: number) -> number = n-1;
```

Callback bindings are lexical. Filtering, sorting and selecting values retain
their source/control dependencies. Bounds reject excess work rather than silently
dropping arbitrary data; `take` is an explicit application decision to select a
prefix. An action's bounded `for ... in ... limit ...` provides effectful iteration
over a captured list; it is not an unrestricted loop construct (see
[Bounded action loops](#bounded-action-loops)).

## 5. HTML-style views and CSS

Use familiar native elements with typed dynamic expressions:

```wodget
view {
  <section class="results">
    <label for="query">Search</label>
    <input id="query" bind:value={query}>
    {#if can_search}
      {#each visible as company key company.id}
        <button on:click={choose(company)}>{company.name}</button>
      {/each}
    {:else}
      <p>Enter at least two characters.</p>
    {/if}
  </section>
}
```

Templates are parsed by the language, not by the browser's HTML error recovery.
Close non-void elements explicitly; `input`, `br` and `hr` use `>`, not `/>`.
Interpolate scalar values as `{expression}`. Text becomes text nodes and is not
interpreted as markup. Entity spelling and meaningful whitespace matter.

`bind:value`/`bind:checked` target admitted actor-local state paths. Controlled
`value={...}`/`checked={...}` plus typed handlers are useful for reusable components
and derived presentation. Events expose closed payloads (`event.value`,
`event.number`, modifiers, coordinates, etc.), not browser Events or nodes.
For long bound text, pass the checked state to actions rather than reading the
ordinary-text-limited `event.value`.

CSS belongs in `style { ... }` blocks with ordinary selectors and declarations.
The checker admits a bounded subset, retaining cascade order. CSS has no effect
authority and does not isolate actors' visual surfaces. Attribute/element support
depends on the selected profile; do not assume that every browser HTML attribute,
resource URL, CSS function or third-party widget is admitted.

Local graphics include linear-gradient backgrounds, scaleX/scaleY transforms,
transform-origin/transform-box and SVG fill/stroke/stroke-width. Touch policy
admits auto or manipulation; browser-state selectors cannot switch it, while
author-controlled classes can. New paint values cannot reference URLs or fragment
paint servers. Use a visible focus replacement if you set outline: none.
Geometry effects of CSS transforms and animations remain outside flow-contract analysis.

IDs and references are scoped during lowering to prevent collisions between
owners. Keyed rows use stable typed keys; position in a list is not a substitute
for domain identity. Duplicate keys reject instead of defining ambiguous reuse.

## 6. Components compose within actors

A component can have typed read-only props, instance-local state, local actions,
typed output events and slots. It does not create an actor or obtain capabilities.

```wodget
component Counter {
  prop title: text;
  event choose: number;
  state count: number = 0;
  action increment() { set count = count + 1; }
  view {
    <section>
      <h3>{title}</h3>
      <button on:click={increment()}>Add</button>
      <button on:click={choose(count)}>Choose</button>
    </section>
  }
}
```

An owning actor connects `on:choose={select(event)}` to its typed action. Local
component actions update local cells; the actor decides which authorized effect,
if any, follows an output. This makes presentation reusable across actors with
different permissions.

Instances have distinct state. Prop changes retain an instance; a stable keyed
reorder retains its cells and DOM identity. Removing a keyed/conditional instance
disposes owned work; remounting initializes fresh state. A component library
does not introduce module singletons or shared actor state.

Ordinary slot content uses the caller's lexical scope. Named fills select outlets.
The default `web-uix-1` profile (used by
`wodget.dev`, `libraries/{ui,themes,charts}`, and the gallery) additionally
scopes CSS per actor and component (preventing global style leakage across
actors) and supports reactive prop defaults, optional prop omission, typed slot
parameters, required fills, fallback content, and explicit generics:

```wodget
slot item(row: Row) required;
```

The outlet supplies `row={...}`; a caller binds it with
`<fill name="item" let:row="record">...</fill>`. Bound values are read-only.
An explicitly empty fill suppresses fallback. Receiver visibility and slot
arguments retain conservative control dependencies.

The `web-uix-1` output subprofile supports optional listeners (`event changed?:T`)
and `emit changed(value);` inside component-local actions. Emissions deliver FIFO
after a successful segment and view flush, retaining origin lifetime. Failure
discards undelivered outputs but does not roll back
local writes. Limits are 64 emissions per segment and 256 pending per actor;
Explicit generic records, unions, functions, components and behaviors are implemented under `web-uix-1`.

## 7. Actions make effects explicit

Shared local-host writes use `invoke capability(value);`. Query/mutation calls can
be awaited in actions:

```wodget
action save(request: Edit) concurrency drop lifetime actor {
  await settled outcome = update_record(request);
  match (outcome) {
    Returned(result) => { set message = "A validated reply arrived."; }
    Failed(problem) => { set message = "The operation failed without an ambiguous write."; }
    Unknown(receipt) => { set message = "The write may have applied; reconcile before retrying."; }
    Cancelled => { set message = "Cancelled before an ambiguous mutation dispatch."; }
  }
}
```

This illustrates host outcome handling; a real `Returned(result)` often contains
a second domain union such as Saved/Denied/Missing/Conflict and must be matched
before claiming success. The provider's closed contract distinguishes these cases.
`Unknown` is not an ordinary failure to retry automatically.

When the application deliberately treats all non-returned outcomes alike, the
same statement can use `Returned(result) => { ... } _ => { ... }`. `_` is reserved,
must be the single last default, and requires at least one named arm. `_(e)` is
allowed only when all remaining variants have one identical payload type;
`Failed`, `Unknown` and payloadless `Cancelled` do **not** meet that rule, so use
bare `_` in this example. An unreachable bare default warns with
`MATCH_UNREACHABLE` and still compiles. A default with a binding but no remaining
variant has no inferable payload type and is rejected. No implicit retry or
success interpretation is introduced.

| Action option | Semantics |
| --- | --- |
| `concurrency drop` | Ignore another dispatch while this action is active; default. |
| `concurrency latest` | Retire previous executions and start the latest. |
| `concurrency queue` | Start bounded queued invocations in arrival order. |
| `concurrency parallel` | Allow bounded overlap while retaining freshness checks. |
| `lifetime scope` | Dispose work with its initiating mounted scope; default. |
| `lifetime actor` | Continue across that view's removal until the actor ends. |

Local read/write and shared-read versions guard async continuations. Cancellation
and disposal prevent stale publication but do not promise server rollback.
Within one synchronous action segment (up to an `await` or action completion),
shared-store writes are delivered to each peer actor as one atomic `tx_id` batch
so recipients reconcile and render once without observing torn intermediate
store states. Across an `await` or external provider calls, statements are
sequential rather than a distributed transaction; use `await settled` outcomes
when effect ambiguity matters.

### Bounded action loops

Actions (in actors, components, or behaviors) support bounded sequential
iteration over a captured `list<T>` with `for ... in ... limit ...`:

```wodget
action publish_batch(items: list<text>) {
  if (length(items) <= 20) {
    for item in items limit 20 {
      invoke publish(item);
    }
  }
}
```

- **Header syntax:** Write `for binding in list_expr limit N { ... }` with **no
  parentheses** around the header (unlike `if (...)` and `match (...)`).
- **Scope:** Allowed only as an action statement — not in pure `fn` or `derive`
  expressions (use `fold`, `map`, `filter`, etc.) or `view` templates (use
  `{#each ... as ... key ...}...{/each}`).
- **Types and shadowing:** `list_expr` must evaluate to `list<T>`. `binding` is
  scoped to the loop body, cannot be `event`, and cannot shadow any existing
  local, parameter, ref, shared `data`, `state`, `derive`, `resource`, `action`,
  or component member.
- **Static bounds:** `limit` is required and must be an integer literal in
  `1..=100` (default `action_loop_iterations`). Across an action, static
  estimates cap total iterations (`limit * (nested_iterations + 1)`) at `1,000`
  (`action_iterations`) and total effects (`limit * nested_effects`) at `1,000`
  (`action_effects`). Use `take(items, N)` or an explicit `length(items) <= N`
  guard when inputs may exceed `limit`.

## 8. Resources model asynchronous observations

Inside an actor with an approved `list_companies` query:

```wodget
resource results: Page = list_companies(Search { query: query })
  when length(query) >= 2;
derive rows: list<Company> = value_or(results.data, Page { items: [] }).items;
action reload() { refresh results; }
```

The request's input expressions are watched. The `when` clause gates activation;
an optional `watch` expression adds explicit invalidation. The resource exposes
typed data and lifecycle state rather than a raw promise. A changed input retires
the old generation, and late responses cannot overwrite the current result.

`data` is optional; `pending`, `error`, `status` and typed `settled` snapshots let
the view represent loading, partial results and failure explicitly. Reading an
upstream resource's `.data` creates a readiness dependency even behind a fallback
expression. The scheduler requires an acyclic dependency graph.

Reusable `querydef` declarations specify exact query requirements without grants.
An actor binds a requirement to a capability it already has. Optional bounded
cache, cursor and keyed-family clauses support paginated and multi-key views.
Caches belong to resource declarations within actors; imports do not produce a
global cache or cross-actor deduplication.

Mutation invalidation is declared and policy-approved. Accepted domain results
can invalidate admitted readers; invalidation grants no new reads and is not a
transactional server snapshot. 

## 9. Forms, navigation and browser facilities

`form editor: Draft = {...};` gives an owned draft, baseline, dirty/touched
state and generation tracking. Validation is pure logic returning typed issues.
`form_capture` snapshots an intended submission; it neither validates nor submits.
`form_accept` can advance the baseline while preserving edits made after capture.
Reset and remount retire old submissions.

Native navigation, managed dialogs, timers, preferences, shortcuts, anchored
popovers and drag interactions enter through checked constructs and host service
contracts. Host effects run at defined lifecycle boundaries, not during arbitrary
render evaluation. Navigation and preference storage are capabilities and need
their policy grants like any other.


An app may declare, once and only in its entry file,
`browser host contract trusted_document_observers;`. The declaration says that
the program requires a host that declares itself the trusted-document host of
that name: the emitted program records the profile `trusted-document-v1` and
requires the feature `UIX-02.trusted-document-host`, and the runtime refuses to
start when the host and the program do not name the same profile. It says
nothing about what the document displays, marks no value private, does not
authenticate the host and does not establish that the screen is physically
isolated; the host remains a trusted boundary. Only neutral admission under
`web-uix-1` (`providers-check`, `--target=wasm providers-compile`, or legacy
`providers-compile --experimental`) admits a source that carries it. `check`,
`compile-wasm`, and legacy `compile` reject it with `UIX_PROFILE` at the
declaration, so no flow contract can be checked for such a program
(see [the build chapter](building.md#host-contract-declaration)).

Reusable `behavior` definitions package local state/resources/actions behind
typed value inputs, operation requirements and exposed outputs/actions. They are
statically specialized inside an actor. A requirement must bind to an existing
approved capability; behaviors cannot capture arbitrary caller/shared state.

## 10. Modules, identity and large applications

Use named exports/imports, aliases and explicit re-exports:

```wodget
// In a library:
export record Item { id: text; title: text; }
export fn item_title(item: Item) -> text = item.title;

// In a consumer:
import { Item, item_title as title } from "./model.wodget";
```

Relative `.wodget` paths resolve within the selected project root. Cycles, private
exports, path escapes and dependency symlinks/reparse points reject. Each file is
included once. Definitions retain their own file's lexical scope rather than
capturing similarly named helpers in the importer.

An imported declaration's identity is `M$path/to/file.wodget::Name`. Aliases preserve
identity; moving the defining file changes it. Independent policies must name the
canonical schemas when those types cross operation/shared-data contracts.

Organize a large app around domain schemas and pure helpers, reusable query
requirements, presentation components, and explicit actor/effect wiring. The
current module grammar deliberately keeps actors/data/capability declarations
in the app. A module refactor alone does not split that authority boundary.

See `examples/modules/` and `examples/crm/` for larger multi-module examples.
`web-uix-1` is the default profile, enabling actor/component-scoped CSS,
generics, `libraries/{ui,themes,charts}`, and interactive host adapters;
pass `--target-profile=web-legacy` when compiling older legacy sources that
require backwards-compatibility mode.
Additional UIX capabilities (such as file/media handles) remain future work; a
design spec is not evidence that its full API is implemented.

## Reusable collection and document helpers

Use `join::<ExportText>(lines, "\n")` to join ordinary text into a declared larger
text type. Named-text `split` preserves its element type. It rejects an oversized
result even inside `length`. The default limit is 1,000 pieces. `take` and
`drop` accept integer counts from zero through the list limit. `chunk` also
requires a positive width. `item_at(items, index)` accepts integers 0..999.
A valid position beyond the last item yields `None`. Invalid arguments reject
the expression with `VALUE_REJECTED`. See the [operation rules and migration
notes](../language-conformance.md#l4--operation-rules-and-migration).

`map_indexed(items, (item, index) => body)` and
`zip_with(left, right, (a, b) => body)` use distinct non-shadowing lexical bindings;
paired lists must have equal lengths. Neither operation expands the fold meter.

Pass heading records to the [outline library](../../libraries/ui/document-outline.wodget).
This example uses a project-root entry file. The component emits a node key
and the actor keeps the selection.

```wodget
app "Outline" {
  import { OutlineItem, DocumentOutline } from "./libraries/ui/document-outline.wodget";
  layout workspace;
  actor main {
    state headings: list<OutlineItem> = [{ node: "intro", level: 1, text: "Welcome" }];
    state selected: option<text> = null;
    action choose(key: text) { set selected = key; }
    view {
      <DocumentOutline items={headings} current={selected} on:chosen={choose(event)}></DocumentOutline>
    }
  }
}
```

The [editor app](../../examples/document-editor/app.wodget) declares a typed
view capability. Its [policy](../../examples/document-editor/policy.json)
binds it to the `document_editor` host adapter. The actor supplies the current
document and revision and handles the resulting events.

```wodget
capability editor view(EditorInput) -> EditorEvent;
```

Numeric CSS values use declared `@parameter` properties and
`style:--name={number}`.


Controlled input and textarea components can use on:valuerejected to receive a typed
FormValidationEvent when an edit exceeds its admitted value limits. Keep a local
validation state and disable submission until corrected; an explicit discard may
remount the keyed component to clear a rejected native buffer even when the model
is already empty. See CommentComposer for this pattern. Invalid text is never
forwarded in the refusal payload.

Store revision and selection data in your own records. When a new revision
arrives, clear or reconcile stale selections before displaying annotations.
The actor controls persistence and validates the event against its current model.

Named-text `split` validates the resulting list, including every scalar's
refinements. A split Zone identifier cannot silently become two invalid Zones.
The reusable CommentComposer exposes `reset={generation}`: increment it to
discard even a rejected buffer whose accepted text was already empty. It reports
validity recovery; ordinary model changes retain the control.

CSS numeric parameters use initial-value,
for example @parameter --size { unit:px; min:0; max:800; initial-value:100; }.
Keyframes accept literal color properties, opacity and checked transforms.
Hover/focus-triggered animations are supported. Geometry and occlusion effects
of animations, transforms, opacity and transitions are excluded from flow analysis
(limit 11); passed rules do not establish absence of those indirect flows.
## Local anchored popovers

In web-uix-1, an `anchor` is a view relationship. Use
`anchor={button_ref}` to attach a controlled popover to an author element.
For the editor host, use `anchor={selection_anchor(editor_ref)}` with an
`element_ref<editor>` owned by the same actor.

Components may accept `prop at: anchor;` and scoped slots may forward it. Anchor
values cannot enter state, derives, records, collections, actions, pure functions,
capabilities or shared data, or be compared/converted to text. Coordinates and DOM
nodes are never language values. Conditional anchor expressions preserve ownership.

`on:anchorlost` receives DialogEvent `{reason:"anchor_lost"}`. Loss hides and
latches that opening cycle until open becomes false then true. Clipping hides and
resumes silently. Document revision changes, unmounts, hidden/inert owners, modal
exclusion and removed/reused keys retire a binding. F6 within the owning host
enters related controls and Shift+F6 returns. `libraries/ui/anchored-popover.wodget`
packages these rules. IR 50/51 and
UIX-02.refs.anchors are required. selection_anchor(editor_ref) follows the editor retained selection; UIX-07.editor.anchors is additionally required.

Editor selection anchors use the retained committed model selection and same-actor
editor reference. F6 enters controls without discarding that selection; Shift+F6
restores it after editor focus returns. Async input updates suspend positioning,
reset/replacement retires the opening, and IME transient DOM is not interpreted as
model data. This internal bridge is negotiated by UIX-07.editor.anchors (IR 50/51);
it exposes no rectangles, DOM nodes or native Selection to source code.
