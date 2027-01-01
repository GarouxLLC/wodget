# Language acceptance cases on the integrated tree

**L3 transfer supplement.** [A1–A9](t5-t7-transfer.md#evidence-map) use
the same reviewed sources on five opt-in projection paths. Run the
explicit browser commands in that supplement separately. Ordinary
conformance runs do not include the ignored local HTTPS suites. Keep
the B3 and R2 gates open for untested shipping combinations.

[L2 through L4](language-stability-plan.md) share one set of inputs for current
authoring, syntax review and eventual release acceptance. These are synthetic
local tests starting from `6456ac6`. They cover removing hydrated rows in 6C
and reporting rejected events in the browser. L4 applies the same expectations
to Web/SES and every actor mode.

## F2, F3 and P1

The [55 additional cases](../fixtures/language/bounds/functional.json)
extend the 78 earlier cases to 133 each for default, raised and complete
values. They include transient callback results observed only through
`length` or `has_value`. A 4,097-byte string and a nested 1,001-item
list distinguish default from raised limits. A 5,005-byte plain string
exceeds both bounded configurations. Reduced limits use their own fixture.
The [invoice terms app](../fixtures/language/functional/app.wodget)
exercises the price and reference inputs, calendar buttons and expiry interval
across the same seven Chromium configurations. The [language guide](functional-language.md)
specifies absence, overflow, evaluation order and the deferred trials.

## L2 · Sales desk

Run [the app](../fixtures/language/workflows/app.wodget) with its
[policy](../fixtures/language/workflows/policy.json). One actor owns the
three workflows. There are no services, provider credentials or write grants.
The report uses the whole pipeline even when the list is filtered. All saves
are local. A reload restores the original fixture.

| Workflow | Acceptance trace | Cost or gap visible in the current source |
| --- | --- | --- |
| CRM list | Search for `cED`, win Cedar, clear search. Aster stays open, Birch stays won and Cedar retains its identity and new stage. | `let` computes the ASCII search needle once. `advance` and the [board](../examples/crm-board/app.wodget) use `with` to keep untouched fields. Search still covers ASCII case changes only. |
| Date and money | Save leap day 2028 and USD 19.50. Try 2027-02-29, then 19.999 with a valid date. Preserve the raw draft and previous receipt through both failed saves. Correct to March 1 and USD 20.25, then save. | A named date constructor and a decimal parser return options. They lose the reason for failure. Nested matches keep invalid edits out of the receipt. Display uses canonical text with a literal currency code. Localized formatting, arithmetic, rounding and persistence need separate cases. |
| Grouped report | Open and Won counts move from 2/1 to 1/2 in first-seen order. Check the numeric labels, SVG bar widths and complete Markdown before and after the move. | `group_by` evaluates the stage once per row. The chart scale is fixed for three records. Markdown is generated as text for copying, with fixed stage names. Arbitrary Markdown parsing, escaping untrusted labels and a rendered preview belong to the confined document work. |

### L3.3 · Workflow checks

Each save increments a submission count after the handler evaluates the
draft. The test waits for that acknowledgment and checks counts 1 through 4.
Both invalid saves must preserve the previous receipt and the attempted input.
Closing the last open deal removes the Open group. Reopening Cedar then
produces Won (2) followed by Open (1). Alphabetical sorting would reverse
that order. The checks cover the visible counts, bar widths and Markdown.

The compiler supplies the main landmark in the default layout. The fixture
uses a div, and the browser checks for exactly one main landmark. The
[static regression](../tests/wcag_a11y.rs) covers an authored main inside the
default shell. The strict static check reported zero fixture violations. The search,
date and amount fields have labels. The report pairs decorative bars with
visible text. **Review before release** how keyboard focus moves when the
winning button disappears, whether status changes are announced once and
whether users can identify and correct both invalid fields. The single status
currently prioritizes the date and lacks a per-field error association.
DOM observations do not establish WCAG conformance or assistive technology
behavior.

### Regression found by the workflow

On the original 6C broker, filtering after successful hydration removed the
whole app. The row contained adjacent text nodes. SSR inserted `<!--wt-->`
separators and the broker tracked those comments with synthetic IDs.
The removal command included the synthetic IDs even though the shell
had no handles for them. The shell correctly stopped on the missing handle.
The [WHST projection](../crates/fetch-broker-wasm/src/host_session.rs)
now sends only bound handles in traversal order while the broker retires the
full subtree. It rejects direct attempts to bind or remove a synthetic ID.
Keep the mixed text and interpolation in this fixture. Rebuild the
`candidate-host` broker when moving from the original integrated revision.

### Syntax review

Keep the runnable source above as the “before” program. The right column
sketches possible syntax only. R1 still needs to decide the spelling, type
rules and resource budgets.

| Today | Proposal for review | What the same trace should protect |
| --- | --- | --- |
| `Deal { id: row.id, name: row.name, stage: "Won" }` | `row with { stage: "Won" }` | Preserve the nominal type, identity and all other fields. Evaluate the source once. |
| Nested `match (day)` and `match (price)` with two `None => saved` arms | `value_or(zip_option(day, price, (d, p) => text(d) + " USD " + text(p)), saved)` | Combine two present values without fake defaults. Consider a library helper before adding syntax. Preserve raw inputs and reject excess fractional digits. |
| `map(distinct_by(deals, d => d.stage), first => Total { stage: first.stage, count: length(filter(deals, d => d.stage == first.stage)) })` | `map(group_by(deals, d => d.stage), g => Total { stage: g.key, count: length(g.items) })` | Preserve encounter order, charge retained group data to the budget and keep chart and text consistent. |

## L3 · Collection and text bounds

[Cases](../fixtures/language/bounds/cases.json) supply independent expected
outcomes, types, direct state reads and limits. The [template](../fixtures/language/bounds/app.wodget.in)
and [policy](../fixtures/language/bounds/policy.json) fix the other inputs.
The [Rust runner](../crates/wodget-ssr/tests/language_conformance.rs) substitutes
1,001 copies of ASCII `a`, with `xs = [10,20,30]`, `word = "abcd"` and `n = 0`.
Keeping the counts in state exercises dynamic checks. Spaces around subtraction
matter because a hyphen can be part of a name.

| First six cases from [L1](language-freeze-evidence.md#where-the-runtimes-disagree) | L4 default on all targets | Earlier VM result |
| --- | --- | --- |
| Count items after splitting 1,001 letters on the empty string | `VALUE_REJECTED` for an oversized intermediate list | 1001 |
| Count chunks of width zero | `VALUE_REJECTED` | 3 |
| Count items after taking 1.5 | `VALUE_REJECTED` | 1 |
| Count items after dropping −1 | `VALUE_REJECTED` | 3 |
| Read index −1 | `VALUE_REJECTED` | absent |
| Take two letters starting at −1 | `VALUE_REJECTED` | `"ab"` |

Seven controls fix the other side of each boundary. Splitting 1,000 letters
succeeds. Width 2 produces two chunks. Taking zero yields no items and dropping
zero retains three. Index 3 is valid absence, index 0 yields 10 and a start
of 1 with count 2 yields `"bc"`. An eighth control evaluates `sqrt(n - 1)`.
Every backend must reject it with `MATH_DOMAIN`.

**Data, control and effects.** Each expression reads only the state named
in its row, with no input-dependent branch or external effect. Native cases
declare typed derives, inspect the decoded state references and evaluate each
derive independently. The browser builds a separate action for each row.
The clicked button controls which expression runs. Success writes one tagged
result to local state, displayed as text. An absent item renders as `null`.
Rejection must produce a fresh diagnostic and leave the previous result intact.
Timeouts, console errors and unrecognized outcomes fail the run. The case
policy grants no capabilities. These observations cover the listed expressions
and mutations. They are not a security proof.

### L3.1 · Rejection and runtime health

An initial success seeds a non-default result. Web/SES must update its runtime
status for each rejection. WASM must dispatch one event and append one matching
error. A second action reads back the committed result with an advancing counter.
This distinguishes rollback from a dropped click, a reset or an unchanged view
over mutated state. The observer checks readiness, hydration, unexpected errors,
faults and rejected frames on mount and after each interaction.

Rebuild the actor WASM for both runtime pairs. The optional
`actor_last_diagnostic` export distinguishes `VALUE_REJECTED` and `MATH_DOMAIN`
without returning actor data. Older actors produce a generic dispatch error
and cannot pass the typed rejection check. See the [ABI contract](contracts.md).

The [render rollback fixture](../fixtures/language/bounds/render-rollback.wodget)
separately exercises WASM event transactions. It writes two fields, including
a negative SVG corner radius that fails during rendering. Each of the three
fresh WASM modes must report 34 consecutive `VALUE_REJECTED` results and
recover the original fields after each one. This exceeds the 32-entry error
history. The counter makes the 33rd and 34th failures observable. This test
is specific to the WASM rendering boundary.

### L3.2 · Acceptance modes

| `WODGET_CONFORMANCE_MODE` | Required result |
| --- | --- |
| `baseline` (default) | Web follows the proposed rules. VM targets must match the exact [recorded differences](../fixtures/language/bounds/known-vm-differences.json) and the proposed rules everywhere else. Remove a baseline entry after reviewing a repair. |
| `strict` | Compare every outcome to the proposed rule, ignoring the inventory even when a repair makes an exception stale. |
| `release` | Require an empty exception inventory and apply the strict comparisons. |

## L4 · Operation rules and migration

All six operations reject invalid arguments with `VALUE_REJECTED`. A count,
width or index must be a finite integer. The bounds are inclusive.

| Operation | Accepted input and result |
| --- | --- |
| `split(text, separator)` | Up to `list_items` pieces (default 1,000). Empty separators iterate Unicode scalars. Other separators keep empty fields, including the last. Each piece keeps the source text type. |
| `chunk(items, width)` | 1 through `list_items`. A final short chunk is valid. |
| `take(items, count)` | 0 through `list_items`. Zero yields an empty list. A count past the end returns the entire list. |
| `drop(items, count)` | 0 through `list_items`. Zero retains the list. A count past the end yields an empty list. The remainder must fit the list limit. |
| `item_at(items, index)` | 0 through 999, independent of list overrides. A valid index beyond the last element returns `None`. |
| `substring(text, start, count)` | 0 through `named_text_bytes` for start (default 400,000) and 0 through `text_bytes` for count (default 4,096). Positions count scalars. Stop at the end. Zero count or a start beyond the end yields empty text. |

These operation bounds also apply to complete values. In bounded mode the
result is subject to `value_nodes`, `value_bytes` and `value_depth` before
the next operation runs. For example, `length(split(source, ""))` needs a
node for the list plus one for each scalar. Complete values retain
`complete_value_depth` and omit the aggregate node and byte checks.
The [reduced cases](../fixtures/language/bounds/reduced.json) exercise
the boundaries at 32 nodes, 128 UTF-8 bytes and one level of nesting.
Bounded values have
additional result checks. For example, 1,025 four-byte scalars fit the
substring count bound but exceed the default plain text byte budget.
`Json::encode` and `decode_json` retain their independent conversion limits
of 1,000 list items and 4,096 bytes of ordinary text. A conversion outside
those limits yields absence. The argument expression must succeed first.
Provider and document transports have their own checks.

**Migrating existing apps.** Recompile the app and deploy matching actor
WASM, broker, manifest and WIR together. Rebuild SSR artifacts too. Older
WIR lacks per-call overrides, so a new actor reads ordinary calls with the
public defaults. Regenerate Web/SES bundles to pick up the codec checks.

- Validate user-supplied numbers before invoking these operations. Choose an
  explicit rounding rule if the app accepts fractions. Handle zero separately
  for chunk widths. Remove negative sentinel indices before calling `item_at`.
- Check input sizes or process smaller records when splitting large reports.
  The old actor could silently return only 8,192 pieces. The new behavior
  rejects excess pieces even inside `length`. Raising the program limit can
  allow larger intermediate lists. It cannot enlarge the JSON conversion limit.
- Keep the original text type in mind. Splitting a currency code into letters
  or a configured zone into invalid zone names rejects the result.

### Evidence and exclusions

F1 adds 17 cases to the original 61. The resulting 78 cases include
both directions of unequal zip, first-key retention, ordered folds, empty
lists, zero-based indices and flatten at and beyond its result budget.
See [F1 decisions](functional-package-decisions.md#f1-existing-operations).
The historical L4 counts below describe the earlier run.

The original L4 release run used UIX1 and [the same app](../fixtures/language/bounds/app.wodget.in)
on Windows in Chrome. Each column runs 61 cases with bounded defaults, raised
limits (`list_items=1001`, `text_bytes=4097`, `named_text_bytes=400001`)
and complete values with default operation bounds. Optional `raised` and
`complete` entries in the fixture replace the default expectation for that row.

| Target | Direct VM evaluation | Fresh mount | Static SSR and hydrated mount |
| --- | --- | --- | --- |
| Web/SES | Inapplicable | 183 passed | Unsupported by the WASM SSR host |
| Shared VM | 183 passed | 183 passed | Initial state and 183 hydrated actions passed |
| Immediate isolated | 183 passed | 183 passed | Initial state and 183 hydrated actions passed |
| 6C isolated | 183 passed | 183 passed | Initial state and 183 hydrated actions passed |

This covers 549 native evaluations and 1,281 browser actions plus rejection
readbacks. Sales desk and 102 WASM render rejections with recovery run under
bounded defaults. Static SSR checks the initial report, form and list count
or the untouched result sentinel. Browser actions after hydration require
a live handle with successful hydration and no fallback. The exception
inventory is empty. Safari, Firefox and Opera remain outside this run.

## Running the cases

From the repository root, run the native tests and the static authoring check.

```powershell
cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --test language_conformance -- --nocapture
cargo run --locked -- --require-wcag-aa check fixtures/language/workflows/app.wodget fixtures/language/workflows/policy.json
```

For the full matrix, build the [two runtime pairs](wasm-target.md#selecting-the-isolated-runtime)
in separate directories. Point each variable at the directory containing both
WASM files. Set `BROWSER_BIN` if Chromium is outside the usual locations.

```powershell
$env:WODGET_STAGED_RUNTIME_DIR = (Resolve-Path target/runtime-6c/wasm32-wasip1/release).Path
$env:WODGET_IMMEDIATE_RUNTIME_DIR = (Resolve-Path target/runtime-immediate/wasm32-wasip1/release).Path
cargo test --locked --manifest-path crates/wodget-ssr/Cargo.toml --test language_conformance -- --include-ignored --nocapture --test-threads=1
```

Set `$env:WODGET_CONFORMANCE_MODE = "strict"` or `"release"` before the
full run. Unset it afterwards. The older `WODGET_STRICT_CONFORMANCE=1`
setting still selects strict mode. The Chromium CI job runs release mode including
the explicit browser tests. The fixture remains in the SSR crate so the
same driver can check both server output and real browser interaction.

Extend these cases as features are accepted. Keep cross-browser qualification and the decision
about retiring backends separate.
