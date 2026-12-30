# L1 · Wodget language inventory and freeze recommendation

**Keep the release focused on predictable behavior, editing
records, transforming collections and building accessible forms.** Settle the
six observed web/actor differences before freezing. The current language already
has enough structure for substantial apps. The highest-value additions remove
repeated code in those apps without adding another execution model.

This is the scope recommendation for [R1](language-stability-plan.md#r-freeze-and-release).
It is an inventory of `main` at `0a28ef7`, with separate reviews of the CSS
branch at `1425ec9` and the 6C branch at `20e9771`. Proposed syntax below
is illustrative. No language change, release approval or new proof is implied.
See [L1 evidence](language-freeze-evidence.md) for the probes, sources and limits
of the comparison.

## What to finish

| Priority | Complete before freezing | How to decide it is done |
| --- | --- | --- |
| 1. Correctness | Specify consistent bounds and failures for collections, text, numbers and typed conversions. Resolve the six demonstrated differences first. | One table of expected results passes on every advertised target. Report any incompatible fix and migration. |
| 2. Daily authoring | Pure record updates, expression-local bindings, option transformations, flat mapping and deterministic grouping. | Rewrite the CRM board, cart and grouped report without fake defaults, repeated multi-field constructors or repeated list scans for each key. |
| 3. Standard library | Checked money operations, civil calendar arithmetic, small text helpers, and a stable package mechanism with markdown and chart examples. | Replace the handwritten calendar and money workarounds, including invalid input. Existing projects with colliding names still compile. |
| 4. UI and accessibility | Integrate the adjacent CSS work, complete author diagnostics and test controls, focus, announcements and reflow on retained targets. | CLI, editor and browser results refer to the same source. Human review stays identifiable. |
| 5. Release contract | A versioned guide, working examples, conformance corpus, target matrix, explicit unsupported cases and migration notes. | Existing apps preserve behavior and approvals except for enumerated fixes. A new app can be built using the guide alone. |

The freeze covers what authors can write **and what those programs mean**.
Compiler implementation, JS/WASM transport, performance and independently
versioned packages can continue to improve. Keep the web/SES and shared-VM
backends. Track 6C qualification on actual Safari, Firefox and Opera separately.

## Why these features

| Real code | Current cost | Recommended change |
| --- | --- | --- |
| [CRM board](../examples/crm-board/app.wodget#L15) and [cart](../examples/ecommerce-store/app.wodget#L206) | Changing a card stage reconstructs ten fields. Two cart paths repeat unrelated fields just to change quantity. Adding a field requires edits at every copy site. | Add a typed immutable record update. Test one-field changes, null assignment, duplicate/unknown fields and retention of every untouched field. |
| [Board projection](../examples/crm-board/app.wodget#L40) | `flatten(map(...))`, repeated lookups, optional foreign keys and sentinel values obscure which rows survive. | Add `flat_map` and `filter_map`. Reuse `distinct_by`. Benchmark grouped lookups before introducing a map type. |
| [CRM company lookup](../examples/crm/app.wodget#L3427) | A display lookup constructs fallback records to extract a single field. | Lift pure operations over options. Distinguish missing records, present empty text and invalid data. Use existing exhaustive match for different error cases. |
| [CRM formatting](../examples/crm/ui/format.wodget#L3) | Handwritten grouping, decimal padding and appending a UTC suffix mix display, input and time-zone choices. | Evaluate existing `Money::parse`, `format_decimal` and `format_currency` first. Require an explicit policy for local timestamps. Test rounding, empty values, bad fractions and preserving an edited draft. |
| [Date picker](../libraries/ui/date-picker.wodget#L14) | Calculates remainder, leap years, month length, offsets, weekday, padding and month rollover in application code. | Provide civil dates and month arithmetic. Keep display labels and Sunday/Monday grid layout in the UI. Convert the ISO weekday explicitly. |
| [Cart subtotal](../examples/ecommerce-store/app.wodget#L166) and [chart math](../libraries/charts/math.wodget#L87) | Both accumulate numbers. Monetary calculations need explicit precision and overflow. Chart helpers can use ordinary number arithmetic. | Make a checked decimal-by-integer line total and checked sum practical without a float round trip. Keep existing numeric folds for chart data. |
| [Editor](../examples/document-editor/app.wodget#L340) and [markdown adapter](../tests/doc_decouple_regression.rs#L345) | Reusable document records and capabilities exist. Supplying manifests and policy by hand complicates starting a new app. | Package the existing adapter with its schema, version and limits. Preserve approval and diagnostics. Keep document semantics out of the core type system. |

## Inventory

**Existing** means the surface is present in source. **Stable** is proposed work
for the upcoming cut, including features only on a branch. **Trial** means
prototype or measure before including. **Later** means keep outside the frozen
contract. Separate rows distinguish existing behavior from additions.

**Targets.** Shared means the common frontend and intended web/SES and WASM
paths, including shared and isolated actor execution. Rendered expressions
also need SSR parity where admitted. UIX means the default `web-uix-1`
profile. It is distinct from the execution target. Host means an adapter,
policy and applicable runtime are required. Tools means compiler, CLI,
formatter, LSP or MCP. These are implementation scopes, not a certification
that every combination passed. The accompanying evidence lists what ran.

Limits below are ordinary defaults from [limits.rs](../src/limits.rs) unless
qualified. Keep selected overrides, complete profiles and transport ceilings
distinct. In particular, list bounds currently diverge between implementations.

### Language, values and composition

| Surface and spelling | Meaning, limits and gaps | Targets | Disposition |
| --- | --- | --- | --- |
| `app`, `module`, `import { X as Y }`, `export` | Project-relative, acyclic, canonical path identity. Moving a type can change the policy name. 128 files, 512 KiB per source and 4 MiB total. Actors and grants remain in the app. | Shared | Existing. Include a module-move migration example. |
| `bool`, `number`, `text`, named text, `list<T>`, `option<T>` | Finite binary64, Unicode scalars, ordinary text 4,096 UTF-8 bytes, named text up to 400,000 bytes. Context types empty lists and nulls. Ordinary value depth 32 and 20,000 nodes. | Shared | Existing. Publish a limit and failure table. |
| `type Id = uuid`, integer, decimal, date, instant, enum, json | Named constraints and explicit construction. Invalid dynamic parses can return absence. Decimal precision and scale belong to the type. | Shared | Existing. Keep exact vs approximate conversions explicit. |
| `record`, `union`, `Type::Variant`, `match`, `_` | Nominal records require every field. Options, tagged unions and outcomes support payload bindings and exhaustive handling. Nested absence has no independent null representation. | Shared | Existing. Keep closed data and use explicit variants when more than two states matter. |
| `patch<T>`, `changes`, `patch_empty`, `update … using current` | Presence-aware edits and fresh state updates have different semantics. Neither is a pure record copy expression. | Shared | Existing. Distinguish omitted fields from explicit null. |
| Pure record update, for example `card with { stage: to }` | Evaluate the record once. Require an existing nominal type, assignable fields and no duplicates. Keep unchanged field dependencies and enforce size checks. No implicit deep merge. | Shared | **Stable**. Highest-value syntax addition. |
| `fn`, generics, constraints, explicit type applications | Pure typed parameters, no implicit state or capability capture. Recursive calls reject. Default expansion depth 16, 8 generic parameters, 256 specializations per declaration per pass. | Shared, generics UIX | Existing. Keep functions statically resolved. |
| `if … then … else`, operators, field projection | Branching, comparison, short-circuit booleans, arithmetic, text concatenation. Hyphens are legal in identifiers. `n-1` can be one name. | Shared | Existing. Give a spacing hint for accidental subtraction. |
| `let x = expr in body` | Immutable expression-local value, evaluate once on the reached path. Scope only over the body. Preserve `let(x)` calls. No lifetime across an await. | Shared | **Stable**. Reuse typed local lowering if its evaluation semantics fit. |
| Pipeline `xs \|> filter(…)`, payload destructuring, named function references | Require unambiguous parsing, diagnostic spans, inference and preservation of error order. Test `map(xs, trim)` as a statically resolved shorthand. | Shared | **Trial**. Prefer the shorthand over first-class closures. Only freeze if L2 gains justify new syntax. |
| Recursive types, tree operations, bounded recursive views | Positive cycles, wire depth, flow summaries, keyed identities and recovery all need new rules. The current parser/checker rejects recursive schemas. | Shared, UIX and SSR | **Later**. Use a bounded flat hierarchy for the initial tree example. |

### Collections and optional values

| Surface and spelling | Meaning, limits and gaps | Targets | Disposition |
| --- | --- | --- | --- |
| `map`, `filter`, `find`, `any`, `all`, `map_indexed`, `zip_with` | Special callback forms with lexical bindings, no general function values. Equal lengths for `zip_with`. Preserve short-circuiting and order. | Shared | Existing. Reject unequal lengths consistently. |
| `length`, `contains`, `item_at`, `append`, `reverse`, `take`, `drop`, `chunk`, `flatten`, `take_while`, `drop_while` | Default public list limit 1,000. Index and count validation differs today. `item_at` rejects optional elements to avoid confusing a missing index with present null. | Shared | Existing. **Block freeze** on bounds and rejection parity. |
| `sort_by`, `sort_desc_by`, `distinct_by` | Ordered keys, stable ordering and first occurrence. Test ties, duplicate keys and nested keys across engines. | Shared | Existing. Avoid a second `unique_by` spelling. |
| `fold`, `join`, `join::<LongText>` | Left fold with typed seed and 100,000 body steps per outer fold. Typed joins can widen the result within the named text bound. | Shared | Existing. Cover nested work, typed empty seeds and overflow. |
| `has_value`, `value_or`, option `match` | Presence, fallback and explicit branching. `map` accepts lists. | Shared | Existing. Preserve lazy fallback and distinguish invalid input from absence. |
| `map_option`, `and_then`, `filter_map` | Proposed pure transforms. Preserve absence, chain fallible parses without nested options, or retain present results in order. No hidden effect or swallowed errors. | Shared | **Stable**. Require flow tests for presence as well as payload and output cardinality. |
| `flat_map`, `group_by`, `partition` | Charge expanded output before retaining it. Preserve encounter order, first-seen groups and stable partition order. Specify a reusable typed group/pair result instead of introducing open records. | Shared | **Stable** for flat mapping and grouping. **Trial** for partition if two filters suffice. |
| `index_by`, `scan`, `map_accum` | Decide duplicate keys, lookup cost, typed accumulator and bounded outputs. A linear lookup behind an index API would hide repeated scans. | Shared | **Trial** for indexed lookup on the CRM report. **Later** for both stateful transforms absent a second workload. |
| Shortest-list `zip`, `unique_by`, negative-count slice aliases | The proposal would discard unmatched elements or reinterpret invalid inputs. Existing operations already cover the common cases. | Shared | **Later**. Keep `zip_with`, `distinct_by`, `take` and `drop` meanings explicit. |

### Standard library and packages

| Surface and spelling | Meaning, limits and gaps | Targets | Disposition |
| --- | --- | --- | --- |
| `trim`, `lower_ascii`, `upper_ascii`, `split`, `substring`, `code_point_at`, `from_code_point` | Unicode scalar indexing, ASCII case changes. `substring(s,start,count)` uses a count. The proposed `slice_chars` uses an end index. Neither promises grapheme boundaries. | Shared | Existing. Keep one indexing convention for the new API and label it in signature help. |
| `starts_with`, `ends_with`, `replace`, `trim_start`, `trim_end` | Specify literal matching, empty needles, non-overlap, case, whitespace and UTF-8 output limits. Avoid regex or locale dependencies. | Shared | **Stable**. Defer locale-sensitive case conversion and grapheme editing. |
| `number`, `bool`, `text`, `try_text`, `Id(s)`, `Int32::parse`, `Money::parse`, `parse_rounded`, radix conversion | Strict vs human-input parsing, safe narrowing and optional failure already cover much of proposed Parse. Dynamic scale cannot silently change a nominal type. | Shared | Existing. Avoid duplicate UUID, integer or decimal parsers. **Later** for URL/email convenience validators unless L2 needs them. URL syntax alone cannot authorize navigation. |
| `exact_number`, `approx_number`, `from_number`, `rescale`, `from_decimal`, `compare`, `checked_add` | Preserve explicit precision loss and rounding. Integer or decimal narrowing may fail. Check exact signed bounds and distinguish zero from failure. | Shared | Existing. Publish a money recipe with typed errors. |
| `round`, `trunc`, `min`, `max`, `abs`, `clamp`, `floor`, `ceil`, roots, powers, logs and trigonometry | Number operations exist. They do not give arbitrary nominal decimals exact arithmetic. Specify finite-domain failures and precision expectations. | Shared | Existing. Avoid a second Math surface for number aliases. |
| Checked exact subtraction and integer scaling of money | Proposed `checked_sub` for like types and checked product by integral quantity. Preserve type and scale. Overflow returns absence. Require explicit rounding for fractional quantities. | Shared | **Stable** for totals, discounts and differences. **Later** for general mixed-scale multiplication and division. |
| `date`, `instant`, `date_parts`, `epoch_ms`, `from_epoch_ms`, UTC and zone conversions | ISO weekday, calendar components, typed parsing and pinned zone conversion exist. Millisecond conversion discards finer precision. | Shared, zones UIX | Existing. Keep ISO parsing and comparison where sufficient. Document DST overlap/gap behavior. |
| Civil day/month addition, day difference, days in month, first/last of month | Explicit signed integer offsets. Clamp month end. Reject unrepresentable results. Define years 0001–9999 and leap-year cases. | Shared | **Stable**. Add a reusable ISO date constructor. Make calendar component helpers library code when possible. |
| Instant arithmetic and wall-clock `Time` | Define precision of differences, negative offsets and overflow. Local time without date or zone needs a distinct representation. | Shared | **Stable** for checked whole-second offsets and explicitly specified differences. **Trial** for standalone wall time. Avoid making UTC the implicit meaning of a local form field. |
| `format_number`, `format_decimal`, `format_currency`, date/time/elapsed formatting | UIX policy currently admits `en-US`. Explicit zone and formatting tables, finite precision limits. | UIX | Existing. **Later** for multi-locale catalogs, `t(...)`, plural rules and automatic RTL until scope is agreed. Preserve explicit locale input and test RTL layouts now. |
| `decode_json::<T>`, `Payload::encode` | Closed wire subset. Top-level optional decode target rejected. Distinguish invalid JSON, unsupported structure and an absent application value. | Shared | Existing. **Later** for dynamic schema validation. |
| `use std/...` and package identity | Proposed syntax. Resolve offline by canonical version and digest, prevent name collisions, type inputs and outputs, check actual imports and declared limits. No ambient grants. | Tools, Host | **Stable** package contract. Decide spelling alongside existing `Type::method` and module imports. Avoid requiring a public package registry. |
| `std/markdown`, `std/charts` | Existing [markdown](../crates/doc-capabilities/markdown/) and [layout](../crates/layout-capabilities/) code needs packaging. Prove usefulness with document parse/export and Sankey. Publish the exact supported operations. | Host | **Stable** first two packages. Require an explicit supported binding or early diagnostic for each target. Do not silently change provider trust. |
| `std/csv` | Bounded import/export, quoting, line endings, encoding, spreadsheet handling and structured row errors. | Host | **Trial**. Include if the L2 report needs actual CSV exchange. Otherwise ship after freeze through the package contract. |
| `std/tz`, `std/encoding`, `std/json_schema` | Recurrence and full zone data, bounded encodings, and a specified schema subset have independent compatibility and resource costs. | Host | **Later** as versioned packages. Reuse existing zone and typed JSON support for launch. |

### Application programming, UI and tools

| Surface and spelling | Meaning, limits and gaps | Targets | Disposition |
| --- | --- | --- | --- |
| `actor`, `state`, `derive`, shared data, capabilities, layouts and named surfaces | Explicit authority, pure derived values, no cycles, independently approved reads and calls. A logical actor is distinct from an authenticated identity. | Shared, per-actor isolation specific to isolated WASM | Existing. Preserve policy and flow identities on refactors. |
| `action`, `set`, `update`, `invoke`, `await settled`, `cancel`, `match` | Scope or actor lifetime, drop/latest/queue/parallel concurrency, default bound 64. `Returned`, `Failed`, `Unknown`, `Cancelled` include a distinct uncertain mutation outcome. | Shared, Host | Existing. Provide templates for mutation reconciliation, stale edits and cancellation. No implicit retries or hidden unwrap. |
| `for x in xs limit N` | Sequential, captured list. Default bound 100 per loop and static 1,000 aggregate iterations and effects per action. | Shared | Existing. Keep separate from pure transforms. Show preflight failures and behavior across await. |
| `querydef`, `resource`, `when`, `watch`, `refresh`, cursor, family, invalidation | Acyclic dependencies and generation retirement. Defaults include 64 instances, 64 cache entries, 100 pages and 1,000 items. | Shared, Host, SSR by operation | Existing. Document readiness behind fallback, stale results and mutation invalidation. |
| `form<T>`, capture, touch, reset, refresh, accept, submission and issue helpers | Own draft and baseline, retain newer edits after capture. Native constraint failures and server issues need distinct recovery. | Shared, UIX controls | Existing. Require an example with dates, exact money and a rejected edit that can be corrected. |
| `component`, props, events, slots, keyed `#each`, `#if`, behaviors | Preserve keyed local state, dispose removed scopes, explicit caller bindings. Default component depth 16, 512 instances, 64 behavior instances. | Shared, advanced composition UIX | Existing. Include reorder, empty-list, teardown and keyboard cases. |
| Views, `bind:value`, `bind:checked`, typed events, SVG, media, themes, animation and `style:--name` | Closed markup and event vocabulary. Default template depth 32 and 10,000 nodes. Bounded CSS and typed parameters. | UIX, legacy subset | Existing. Document unsupported native attributes and safe equivalents. Preserve text interpolation rules. |
| `scoped style`, `tokens`, `isolated_style`, container rules and `--strict-css` | Adjacent branch. Check overlay admission, selector containment and token inheritance. Main already offers actor/component styling. Default CSS limits include 512 rules and 4,096 declarations. | UIX, SSR, Tools | **Stable** after C1/C2 integration. Keep strict modes opt-in for existing apps. |
| `--a11y-report`, `--require-wcag-aa`, accessible UI library | Adjacent branch includes static checks, browser evidence and a human-review ledger. Exercise labels, contrast, keyboard, zoom, reflow, announcements, focus and error recovery. | Tools, UIX, Host | **Stable** after C3. Audit dialog, menu, accordion, tree, tabs and combobox. Track drawer separately. No automatic compliance claim. |
| Navigation, dialogs, preferences, shortcuts, timers, activation, drag, rich views | Explicit grants, host identity, availability and lifecycle matter. Default route limits include 64 routes and 16 query fields. | Host, target-specific | Existing. Publish support per adapter and embed mode. Keep synthetic session behavior distinct from remote auth. |
| Wire and provider-neutral operations, typed errors, streams, SSR and replay | Trust and supported capabilities differ. A JS confined adapter cannot be assumed to run in WASM. Replayable reads and client-only operations require explicit treatment. | Host | Existing. Define target checks before accepting standard package bindings. Keep policy names and reported eligibility accurate. |
| Flow contracts, limits, formatter, CLI, LSP and MCP | Explicit contract coverage, diagnostics, navigation, completion and edits. Several builtin lists and special callback parsing paths can drift. | Tools | Existing. **Stable** additions need common signatures, source spans, examples and tests across tools. |

## Decisions for the feature review

**Where each change belongs.** Add syntax only for operations that need
lexical scope or knowledge of the caller's record fields. Implement reusable
typed recipes in ordinary Wodget when they can express the same failure and
cost bounds. Keep exact arithmetic, checked expansion and calendar primitives
in the deterministic core where a library would lose precision or build a
large intermediate value. Use versioned packages for document and chart
adapters. This keeps capability approvals visible and lets package releases
continue after the grammar freezes.

**How to evaluate the trials.** In L2 compare each rewrite with the best
existing version on identical input. Record repeated field assignments,
placeholder values, full-list passes, intermediate list sizes and the
diagnostic for one incorrect edit. Require the same observable behavior,
permissions and flow handling. Prefer the current spelling if a prototype
only shortens the example. A helper that removes a placeholder, prevents
a precision error or avoids a repeated scan has a concrete benefit.

1. **Choose evaluation semantics before syntax.** Preserve the current left-to-right
   behavior where specified. For new local bindings, evaluate once upon entry
   even if unused. Preserve lazy branches and fallbacks. Test a failing value
   in a dead branch, a repeated large expression and a shadowed name.
2. **Choose one naming policy.** Keep existing calls and explicit imports.
   Resolve proposed namespaced helpers against declarations in both app and
   module contexts. Avoid reserving `let`, `with`, `group_by` or `std` globally.
   Confirm public spelling with the formatter and completions before publishing it.
3. **Prefer existing types and lowering.** Keep record updates shallow and
   nominal. A missing field on construction is an error. A skipped update
   retains its old field. Assigning null to an optional field clears it. Keep
   `patch<T>` for transport changes. Preserve field-level flow facts.
4. **Separate policies from helpers.** Preserve the strict parser for wire
   values. Human input can opt into normalization. An invalid amount must
   never silently turn into zero or remove a filter. Ask for explicit time
   zone semantics at the form boundary.
5. **Freeze observable behavior.** Require tests for empty, exact-limit,
   one-over-limit, malformed, duplicate and stale inputs. Check field values,
   order, errors, effect counts and information-flow handling, including
   presence, grouping keys, branch choices and list size. A new construct
   with an unsupported analysis path needs an explicit diagnostic or exclusion.

### Example syntax to evaluate in F2

Current code in the CRM board re-lists all fields of a card to move it.
This candidate keeps the existing argument and result types.

```wodget
// Proposal only
fn placed(card: Card, to: Stage) -> Card = card with { stage: to };
```

An example combining existing helpers with a proposed local binding follows.
This binds the normalized value locally without creating extra actor state.

```wodget
// Proposal only
fn display_name(raw: text) -> text =
  let clean = trim(raw) in
  if clean == "" then "Unnamed" else clean;
```

Prototype these before pipelines. Compare diagnostic quality and code size on
the same apps. Drop syntax that only adds a second spelling without reducing
work or ambiguity. Keep the [standard library](stdlib-and-datetime-spec.md),
[collections](recursive-types-and-collections-spec.md) and
[CSS and accessibility](css-i18n-a11y-spec.md) proposals as design inputs.
R1 records final acceptance and any changes to this recommendation.
