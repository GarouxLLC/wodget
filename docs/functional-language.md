# Local expressions, collection operations and pure values

[F2 trials](functional-package-decisions.md#f2-syntax-trials) · [Conformance](language-conformance.md) · [Invoice example](../fixtures/language/functional/app.wodget)

## Local expressions

```wodget
fn advance(row: Deal) -> Deal =
  row with { stage: "Won" };

fn search(rows: list<Deal>, query: text) -> list<Deal> =
  let needle = lower_ascii(query) in
  filter(rows, row => contains(lower_ascii(row.name), needle));
```

Only `let name = expression in body` introduces an immutable expression-local
binding. The initializer runs once, including when unused. The name is visible
only in the body, which extends to the right. Parenthesize the whole binding
before applying a postfix projection to its result. A bare `null` or `[]`
cannot establish the type. Shadowing another local or actor state, derive or
resource is rejected. Calls such as `let(x)` and `with(x)` remain ordinary calls.

`with` is a postfix operation at the same level as field access and indexing.
It takes an application record and at least one field. The base runs once,
then replacements run once in written order in the surrounding scope. Each
sees the original bindings. The result is a full record of the original
nominal type. Untouched fields are shallow copies. Unknown, repeated and
mistyped fields fail during checking or parsing. Use `patch T { ... }` for a
sparse change. The compiler lowers both new forms to typed local bindings,
projections and constructors. No runtime closure or effect capability is added.

## Collections and options

Use inline unary callbacks. The input runs once. Callbacks run in encounter
order, at most once per input element, and stop on the first evaluation
error. Absence is a value. A callback error aborts the action.

| Call | Callback and result |
| --- | --- |
| `map_option(o, x => f(x))` | Skip absent input. A present `T` maps to a non-optional `U`, yielding `option<U>`. |
| `and_then(o, x => parse(x))` | Skip absent input. Return the callback's `option<U>` directly. |
| `filter_map(rows, r => r.tag)` | Keep the present payload of each optional result in order. |
| `flat_map(rows, r => r.lines)` | Concatenate returned lists in order, removing exactly one level. |
| `group_by::<StageGroup>(deals, d => d.stage)` | Return one record per scalar key, in first-seen order. Preserve every member in source order, including duplicates. |

Declare `record StageGroup { key: text; items: list<Deal>; }`. The two fields
must exactly match the key and input types. The type argument can be omitted
when the expected list type or a unique matching declaration visible at the
call site determines it. Importing an unrelated function does not make the
defining module's private record types candidates for inference.
Keys can be text, numbers, booleans or named scalars except JSON. Numeric
zeros compare equal. No sorting, string coercion or last-writer replacement
occurs. A missing or ambiguous group type is a compile error.

An empty list produces no groups or output elements. The list limit applies
even when only the result length is read. Each retained member and new group
is checked against the result type and remaining value budget before insertion.
In bounded mode the plain-text byte limit and nested list limit apply
recursively, even to intermediate results observed only through option
presence. The default list maximum is 1,000. A 1,001-item expansion fails with
`VALUE_REJECTED` unless the configured limit admits it. Complete values retain
the operation limit and use the complete depth limit. Their ordinary aggregate
node and byte checks follow the existing complete-value policy. Flow lowering
tracks member fields separately from option presence, returned list shape and
group membership. An implicitly present record keeps independent field
paths within the optional payload. These are C1 rules with regression tests.

The legacy CRM `ir.json` baseline records the concrete type of each arm of
an optional conditional, including `null` on the absent arm. The whole
conditional retains its option type. This preserves the point where a value
becomes present for field-level flow analysis. The change to branch type
metadata leaves the emitted CRM JavaScript unchanged.

### Deferred collection trials

[Two test-only Rust trials](../tests/functional_language.rs) compare the
Sales desk fixture's three rows with stable filters and first-match lookup.
Partitioning Open vs other rows takes three predicate evaluations instead of
six for two filters. The actual report needs an arbitrary number of stages,
so it uses `group_by`. One lookup per ID took six comparisons across the
three rows, seven after appending a duplicate of the first ID. The index
keeps the first occurrence, matching `find`. Sales updates affect every match,
so substituting that index would change behavior.

The separate synthetic trial takes 500,500 linear comparisons for 1,000
distinct lookups. A tree index builds 1,000 entries and serves 1,000 lookups.
These are operation counts, not timing results. Defer `index_by` until a
repeated-lookup workload needs a keyed result and a public duplicate policy.
Defer `partition`, `scan` and `map_accum` pending additional use cases.

## Pure core

The proposed Date, Instant, Text, Parse and Math families use existing
nominal scalar declarations, associated conversions and free functions.
No namespace import is required. The [call catalog](../src/language/calls.rs)
marks the new free functions as fallbacks. A declared function or scalar
constructor, including an imported alias of either, wins. A record name alone
does not block a callback. A callable declaration that cannot take a callback
reports an error.
Declare `type Day = date;` and `type Moment = instant;` to name the types
used below. Distinct aliases stay distinct.

| Family | Semantics |
| --- | --- |
| Parse | Keep `Day(s)`, `Amount::parse(s)`, `Day::from_parts(year, month, day)`, `number(s)`, `bool(s)` and existing explicit rounded conversions. Invalid checked conversions yield absence. No implicit rounding or dynamic scale change. |
| Math | Existing number operations use binary64. `checked_add(a,b)` and `checked_sub(a,b)` require the same named integer or decimal. `checked_scale(a,q)` accepts a named integer quantity or safe integral number. Exact coefficients retain the declared scale. Fractional, unsafe or out-of-range results yield absence. No mixed-scale multiplication or division. |
| Date | `add_days(d,n)` and `add_months(d,n)` return an optional date. Signed offsets must be safe integral numbers. Months clamp to the last valid day. Years are 0001–9999 in the proleptic Gregorian calendar. `diff_days(a,b)` is a minus b. `days_in_month(y,m)` returns an optional count. `start_of_month(d)` and `end_of_month(d)` preserve the date type. |
| Instant | `add_seconds(t,n)` uses safe integral seconds and preserves the UTC fractional part. Invalid offsets and dates outside the supported years yield absence. `diff_seconds(a,b)` subtracts signed nanoseconds before converting to binary64 and dividing by one billion. Large differences can lose fractional precision. |
| Time and zones | Existing UIX conversions use the explicit zone policy and pinned tables. Local midnight in a gap yields absence. An overlap selects the earlier UTC instant. Standalone wall time remains a trial pending a representation and a workflow. No ambient clock or implicit local zone. |
| Text | `starts_with` and `ends_with` compare case-sensitive literals and accept the empty string. `trim_start` and `trim_end` use Unicode White_Space. `replace(s, needle, replacement)` takes non-overlapping literal matches from the left. Replacement text is literal, including dollar signs. Empty needles fail. No normalization, regex or locale-dependent matching. |

Existing `substring(s,start,count)` and code-point operations index Unicode
scalars from zero, without grapheme segmentation. Text transformations keep
the input type. Replacement checks UTF-8 expansion and any declared UTF-16
limit before allocating the output. The applicable plain or named text and
value-byte ceilings cap output. Invalid replacement or exceeding a bound
raises `VALUE_REJECTED`. The [browser cases](../fixtures/language/bounds/functional.json)
include a 48-digit precision declaration, leap years, dates at both calendar
limits, a fractional interval across 1970, callback failures and multibyte text.
