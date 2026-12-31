# C4 · Locale scope for the stable language

**C4 decision, 2026-12-31.** Keep the UIX-13.v1 English formatting API
and logical CSS. Support one document language and base direction per build.
Defer translation catalogs, additional formatting locales and live language
switching. The [plan](language-stability-plan.md#c-css-accessibility-and-author-tooling)
tracks browser and human review separately.

## Build contract

The following members are optional siblings in the schema 3 policy.

```json
{
  "document": { "language": "ar", "direction": "rtl" },
  "formatting": { "locale": "en-US", "zones": ["Europe/London"] }
}
```

Both document fields are required when the object is supplied. Use two or
three ASCII letters for the language, optionally followed by a four-letter
script and a two-letter or three-digit region, separated by hyphens. Examples
include `ar`, `en-US`, `es-419` and `zh-Hant-TW`. The compiler checks the
shape only. Authors choose the appropriate language and `ltr` or `rtl`.
Formatting remains independently limited to `en-US`. Authors provide
translated copy and, where needed, directional isolates around mixed runs.
The fixture uses U+2066 and U+2069 around a Latin currency amount.

Omitting `document` preserves `<html lang="en">` and the default LTR base
direction. Web/SES, static Web and standalone WASM share the HTML attributes
with SSR, which reads the validated manifest value before first paint.
The ledger records the resolved `document` even when omitted. Embedding
hosts set matching attributes on their own root using the policy or WASM
manifest. Mount and hydration leave an enclosing host document alone.

## Implementation and compatibility

- The compiler and Rust actor share [one currency table](../crates/wodget-dom-vocab/src/currency.rs).
  Actor formatting reads the actual fraction variant, applies the compiler's
  digit limit and uses exact decimal rescaling. This preserves dynamic option
  dependencies and the distinction between an unknown code and a known code
  without a default.
- WIR v13 carries nominal currency and zone scalar tags. The zone schema
  includes only configured names. UTC and fixed offsets are intrinsic.
  A program that only constructs or splits zones omits transitions.
  A failed dynamic parse returns an absent option. Invalid bound edits
  preserve the bound model and block form submission until corrected or
  replaced. Explicit input handlers see the last accepted value. The
  actor's internal JSON schema validator uses the same scalar normalization.
  The UIX checker still rejects direct
  `decode_json::<Zone>` and `decode_json::<CurrencyCode>`. Legacy user
  types retain their own schemas.
- The compiler selects v13 across an isolated bundle if any slice needs
  a nominal formatting schema. Each slice still gets only its own schemas.
  Rounding alone leaves an isolated program at v12. With an unused zone
  policy the plain fixture emits byte-identical WIR to the same fixture
  without a formatting policy.
- Rebuild the actor and WIR together. The new reader accepts earlier WIR
  versions. Earlier readers reject v13. A pre-v13 text schema cannot recover
  a lost nominal constraint. The [regressions](../crates/wodget-ssr/tests/support/locale.rs)
  exercise both the wire boundary and the [workflow](../fixtures/language/workflows/locale.wodget).

## Post-change evidence

The Windows release build of `actor_wasm_runtime.wasm` for
`wasm32-wasip1` grew from 700,573 bytes at PR #42 (`af8ebeb7a3ba`) to
707,378 bytes (`25f0fbdb6eeb`), an increase of 6,805 bytes (0.97%).
The shared runtime carries the pinned codes even for apps without formatting.
No additional browser runtime script is needed.

The regression matrix covers Web/SES, static Web and fresh, server-rendered
and hydrated shared, immediate and staged WASM. It checks both language
selections at 320 CSS pixels, including accessible names, keyboard focus
and tab order, layout of an isolated amount, dynamic precision, invalid and
valid edits, and adoption without fallback. The [edit workflow](../fixtures/language/workflows/locale-edits.wodget)
covers draft submission, binding and handler order, nominal text transforms,
typed joins, dynamic precision and a 16-byte currency output limit.
For failed currency renders, the WASM check runs a subsequent action to
confirm rollback. The Web check only asserts that the displayed values stay
unchanged. A follow-up action after an oversized Web render did not update
the page in a local run. These Chromium observations are limited to the
fixtures. Speech, other browsers and human review remain separate work.

## Baseline at PR #42

- [Policy and checker](../src/language/formatting.rs) use
  `formatting.locale` and `formatting.zones` in `web-uix-1`. Omission defaults
  to `en-US` and no named zones. UTC and valid explicit offsets have separate
  rules. The legacy profile rejects this policy. The app's date, instant,
  exact decimal and integer values remain independent of presentation.
- [The call catalog](../src/language/calls.rs) covers eleven formatting
  functions plus the fallback `format_number`. The latter permits an
  existing user definition. [Plural](../src/values/formatting/mod.rs)
  selects the first string for the integer 1 and the other string for every
  other integer, including −1. Preserve that behavior for existing source.
- [Pinned formatting data](../src/values/formatting/pinned.rs) includes
  currency minor units, zone data and version information. The Web backend
  emits a conditional formatting artifact. [WIR](../src/backends/wasm/ir_encode.rs)
  selectively carries named-zone tables. The actor VM implements formatting
  separately. A common source signature does not ensure common results.
- [The L2 invoice](language-conformance.md) uses canonical text and a
  literal USD label. Its successful save exercises parsing and exact values.
  It cannot establish localized money formatting or the semantics of
  translation placeholders.

## Measured findings

On Windows at `91c81a4`, a temporary Rust driver reused the
[Chromium and SSR harness](../crates/wodget-ssr/tests/support/language_browser.rs)
with synthetic local inputs and the existing release runtime pairs.
The actor runtime SHA-256 prefix was `af8ebeb7a3ba`. Shared VM, immediate
isolation and staged 6C were each observed at fresh mount, SSR first paint
with bootstrap disabled, hydration and after an update. All three hydrated
without fallback. Web/SES and static Web agreed on the two probes below.
The probes recorded DOM text and metadata. They were exploratory, with no
permanent regression tests added.

The [formatting example](../examples/uix-formatting.wodget) plus a dynamic
`format_number` call produced identical 12-value arrays across Web/SES and
all three WASM modes, both initially and after changing the amount and zone.
The existing `cargo test --locked --test uix_formatting` suite passed all
11 tests. More selective inputs exposed the following discrepancies.

### C4.1 · Currency display changed with the backend

Use a decimal with precision 18 and scale 4, stored in actor state. Set
rounding to `half_up`. Change the amount from `1.2345` to `2.7567` through
an action. In each cell the arrow separates the initial display and update.

| Currency and fraction rule | Web/SES and static Web | Shared, immediate and staged WASM |
| --- | --- | --- |
| KWD, currency default | KWD 1.235 → KWD 2.757 | KWD 1.23 → KWD 2.76 |
| KRW, currency default | KRW 1 → KRW 3 | KRW 1.23 → KRW 2.76 |
| EUR, explicit zero digits | EUR 1 → EUR 3 | EUR 1.23 → EUR 2.76 |
| USD, explicit two digits | $1.23 → $2.76 | $1.23 → $2.76 |

The [original VM formatter](https://github.com/GarouxLLC/wodget/blob/91c81a49cee41754d076b9a678e08ccac79fbbaf/crates/actor-wasm-runtime/src/vm.rs#L6970)
read `fraction.kind`, while
[variant values](../crates/actor-wasm-runtime/src/value.rs#L497)
carry `tag` and `value`. The fallback used zero digits for JPY and two
for everything else. This explains both the ignored explicit precision and
the misleading success of the USD example. The discrepancy changes the
displayed amount. This probe did not test persistence.

**Original recommendation.** Decode the actual variant, validate digits and reject malformed
options. Use the [pinned defaults](../crates/wodget-dom-vocab/src/currency.rs)
everywhere. The checker already requires a statically known currency with
a default whenever an explicit digit count is absent. Resolve that default
in checked lowering where possible. Keep dynamic options and their
dependencies intact. Never silently supply two digits. Compare constant
folding, state, function parameters and component props against
[golden values](../fixtures/formatting/goldens.json). Include JPY, KWD,
KRW, CLF, a code without a default, explicit digits and invalid options.

### C4.2 · Dynamic currency and zone constructors disagreed

Use [the example policy](../examples/uix-formatting-policy.json), which
selects New York and London. Read both strings from actor state.

| Expression | Web/SES and static Web | All three WASM modes |
| --- | --- | --- |
| `has_value(CurrencyCode(code))` with `ZZZ` | false | true |
| `has_value(Zone(zone))` with `Asia/Tokyo` | false | true |
| After changing to `USD` and `Europe/London` | true, true | true, true |

An app can therefore take different branches before it even calls a
formatter. The [checker](../src/language/formatting.rs#L177) and
[Web implementation](../src/backends/web/formatting.rs) consult tables.
The [original VM parse path](https://github.com/GarouxLLC/wodget/blob/91c81a49cee41754d076b9a678e08ccac79fbbaf/crates/actor-wasm-runtime/src/vm.rs#L2295)
normalized the underlying scalar, which for these names was bounded text.

**Original recommendation.** Preserve nominal type identity through lowering and add one Rust
admission path for these types. Reuse the pinned currency set and admitted
zone names, including when a program only parses values. Audit split, JSON
decoding, typed inputs and other construction paths against the same rules.
Include explicit offsets, UTC, unknown names and an empty zone list.
Keep failed dynamic conversions as absent options. Measure the effect on
programs with no formatting use. If a new WIR feature is necessary, version
it and test compatibility before publishing bundles.

**Release gate for both fixes.** Add permanent expected-value cases to the
[conformance suite](../crates/wodget-ssr/tests/language_conformance.rs).
Require the reference answer at first paint, after hydration and after
updates, with separate assertions for adoption and fallback. Include both
Web emitters. Run the flow cases for input, option and selector dependencies.
SSR and the client can agree on the same incorrect result.

## Document language and direction at PR #42

The [Web page](../src/backends/web/html.rs), [WASM page](../src/backends/wasm/dom_shell/assets/page/index.html)
and [SSR page](../crates/wodget-ssr/src/shell/document.html) emitted
`lang="en"` with no root `dir`. The [original static page check](https://github.com/GarouxLLC/wodget/blob/91c81a49cee41754d076b9a678e08ccac79fbbaf/src/analysis/a11y.rs#L2934)
checked for a nonempty locale string. It could not establish the language of
the rendered document. [SSR requests](../crates/wodget-ssr/src/stream.rs#L496)
have no explicit presentation selector.

The editor admitted `direction: rtl`, logical spacing and start alignment.
A mixed Arabic/English invoice label retained its text and computed RTL
direction through Web/SES, WASM and SSR hydration. Root language stayed
English. Separate editor probes rejected `lang` and `dir` on a section,
`<bdi>`, `formatting.locale = "ar-SA"` and a `formatting.locales` list.
This measures CSS and text behavior only. Visual ordering, speech, mixed
direction isolation and end-to-end Arabic formatting remain open.

**C4.3 · Original recommendation.** Give the application
one explicit document language and direction, independent of its numeric
formatting locale. Default to the existing English behavior. Agree the
optional policy shape at R1. Generate identical root metadata in each
standalone emitter and specify who sets it for embeds. Expose the resolved
language and direction to the ledger. Test English and Arabic text, keyboard
order, focus, clipping, accessible names, contextual isolation and hydration
with a narrow viewport. Keep the formatting locale explicit in both cases.
If this work is deferred, document the English envelope limit and leave
RTL qualification open.

## Architecture for a later multilingual release

| Responsibility | Proposed owner |
| --- | --- |
| Select an admitted presentation before rendering | Host chooses one immutable build from a manifest. Include the selection in cache identity. No ambient browser locale or hydration-time renegotiation. |
| Validate catalog completeness, signatures, placeholder names, selector types and limits | Compiler and editor share a catalog loader. Start with one bounded data format, literal keys and source locations. Reject missing translations and unexpected arguments. |
| Express translation in application code | Generate ordinary typed functions and named records from the catalog where possible. Keep locale data and plural families in versioned resources. Use a qualified namespace if a new intrinsic proves necessary. |
| Preserve value and control dependencies | Lower interpolation, selectors and formatting options into existing checked expressions before flow analysis. Check restrictive and permitted flows to text, accessible labels and capability arguments. Treat a future mutable locale as an explicit dependency. |
| Keep server and client consistent | Bind document metadata, catalog and formatting digests to the selected bundle. Validate them before adoption or replay. Test a mismatched bundle and locale-aware recovery. |
| Render safely in each output context | Keep messages as data. Plain text and ARIA attributes require text results. Mixed-direction view content may need separately isolated nodes. Never interpret catalog strings as HTML. |

The [original proposal](css-i18n-a11y-spec.md#3-part-b--multi-locale-i18n-and-l10n)
is a design input. Its example `t("key", { ... })` failed to parse in the
editor, and an existing user-defined `fn t` compiled. Its two-argument
currency example also differs from today's three-argument call. Avoid
reserving that name or changing existing arities. A catalog lookup should
remain pure and synchronous. The current [P3 package mechanism](standard-package-examples.md)
uses provider bindings and has a narrower target matrix, so it cannot
currently supply a universal view-level translation API.

**Remaining work.** Keep
human accessibility review in C3a and browser qualification in B3. Defer
catalog syntax, locale-specific plural families, additional formatting
tables, automatic direction linting and live switching until a concrete
multilingual workflow exercises them. These results provide test evidence
only. They establish neither WCAG conformance nor a formal guarantee.
