# C1 · Scoped CSS and accessibility integration

The [proposal](css-i18n-a11y-spec.md) spans three separate release decisions.
The CSS and accessibility changes from `1425ec9` joined the authoring tools
at `6f97e67`, then the isolated shell at `6456ac6`. This review used the
merged tree at `14d296f` plus the C1 regression in this change.

## What authors can use

| Area | Integrated behavior | Evidence |
| --- | --- | --- |
| Style ownership | Component and actor `scoped style` rewrite selectors and stamp owned elements. Caller slot fills retain caller scope. `isolated_style` contains actor surfaces. | [Selector and slot tests](../tests/scoped_css_and_tokens.rs), [Chromium](../tests/css_wcag_browser.rs) |
| Tokens | Global and light/dark `tokens`, custom properties and global typed `@parameter` declarations share variable resolution. Cycles, undefined references and unsafe fallbacks produce diagnostics. | [Typed properties](../tests/typed_styles.rs), [scope and fallback cases](../tests/scoped_css_and_tokens.rs) |
| Overlay | The layout grants an overlay with `<actor-slot name="panel" overlay="true" />`. The slot name alone grants nothing. Strict mode checks fixed positioning, stacking, selector and URL restrictions. Native top-layer targets have separate rules. | The formatter regression reparses the same app with both overlay settings. It admits the ordinary legacy build and rejects the unauthorized strict variant. |
| Static accessibility | Eleven checks cover image alternatives, SVG and control labels, interactive names, table headers, heading order, click/keyboard behavior, positive tabindex, ARIA vocabulary, landmarks and token contrast. | [Rule and CLI regressions](../tests/wcag_a11y.rs) |
| Components | [The library](../libraries/ui/a11y.wodget) exports Dialog, Drawer, Menu, Combobox, Tabs, Accordion, TreeView and LiveAnnouncer. | [Primitive tests](../tests/a11y_primitives.rs) and real keyboard, focus-return, deep tree and live-region cases |
| Runtime | Multi-actor style containment, CRM and editor resize/reflow, focus and contrast baselines, first paint, hydrated computed styles and deferred announcements. | [Browser tests](../tests/css_wcag_browser.rs), [staged SSR tests](../crates/wodget-ssr/tests/css_wcag_ssr_browser.rs) |

The [CLI](../src/main.rs) accepts `--strict-css`, `--a11y-report=<path>`
and `--require-wcag-aa` on check and supported compile commands. The first
and last flags opt into rejection. A report alone leaves the default
warning policy intact. The report records static results, browser evidence
and human review separately. A passing static gate cannot establish WCAG
conformance. Browser baselines may retain existing defects.

## Evidence and remaining decisions

The following records the C1 baseline. See [C2 and C3 evidence](accessibility-evidence.md)
for subsequent coverage, editor reports and the outstanding human review.

The native run covered 141 passing tests across scoped CSS, static rules,
primitives, styles, editor, CLI, LSP and MCP. The additional integration
regression passed with all 14 existing scope tests. The explicit Chromium
run passed 12 cases. The staged SSR suite passed one static and three
browser cases. Both explicit suites now run in the Chromium CI job.

- **C2 and B2.** Extend these results across every retained emitter and host
  configuration. Exercise rejection, rollback and fallback announcements
  separately. Browser tests here use Chromium. The Safari, Firefox and
  Opera qualification hold remains.
- **C3.** The shared editor indexes custom properties and formats the
  integrated grammar. Dedicated fixes for every static rule and matching
  review output across CLI, LSP and MCP remain open. Validate behavior
  for each primitive, including typeahead and assistive technology, before
  accepting its complete interaction model. No named primitive from §4.4
  is missing from the export list.
- **C4 and R1.** No checked message catalogs, typed interpolation,
  locale-selection contract or LTR/RTL hydration matrix landed here.
  Logical CSS properties alone do not implement those features. Decide
  locale scope separately before freezing the language.
