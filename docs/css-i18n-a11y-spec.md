# Wodget Scoped CSS, Multi-Locale i18n, and WCAG Accessibility Specification

**Status:** Proposed specification (open-source Wodget language and tooling extension).  
**Target profile:** Default `web-uix-1` (backwards-compatible via opt-in syntax and flags; zero breaking changes to existing `.wodget` apps).  
**Verification scope:** C1 engineering specification. Static CSS, i18n, and WCAG checks live in the frontend compiler/tooling boundary (`L-A1`) and do not expand the Verus proof surface in Stages 5–7.

---

## 1. Design Principles

1. **Backwards compatibility first:** Existing global `style { ... }`, single-locale formatting policies, and unannotated views continue to compile unchanged. Stricter CSS and WCAG rules are opt-in (`scoped style`, `--strict-css`, `--require-wcag-aa`) until a future major profile/edition.
2. **SSR and AOT determinism:** No ambient browser state (`navigator.language`, runtime CSS-in-JS injection, or dynamic stylesheet mutation). Scoped CSS, locale tables, and static ARIA structure are determined at compile time and passed explicitly across SSR and hydration.
3. **Confinement alignment:** Visual containment and static CSS admission narrow visual-spoofing and CSS-selector exfiltration channels without requiring Shadow DOM changes to `dom_broker` or `broker_adopt_subtree` before Stage 7C/7D.
4. **Honest compliance scoping:** Accessibility checks explicitly separate **statically enforced** criteria, **automated Chromium layout checks**, and **human-review obligations** — never overclaiming full WCAG compliance from static analysis alone.

---

## 2. Part A — Scoped CSS, Design Tokens, and Visual Containment

### 2.1 Compile-Time Scoped Styles

Components and actors may declare `scoped style { ... }` alongside existing global `style { ... }`:

```wodget
component StatusCard(title: Text, tone: Text) {
  scoped style {
    .card { padding: var(--space-3); border: 1px solid var(--border); border-radius: 6px; }
    .title { font-weight: 600; color: var(--text); }
  }
  <article class="card">
    <h3 class="title">{title}</h3>
  </article>
}
```

- **Compilation:** At compile time, the compiler assigns a deterministic scope token (e.g. `data-w-s="<short-hash>"`) to the component/actor's emitted root/descendant elements (admitted in `crates/wodget-dom-vocab` under controlled compiler-emitted attributes) and rewrites selectors inside `scoped style` to match within that scope (or emits native `@scope ([data-w-s="..."])` where targeted).
- **Zero runtime JS cost & full SSR parity:** Rewritten CSS is emitted into the static bundle stylesheet; SSR HTML includes the same scope attributes so first paint is styled immediately with zero FOUC or hydration mismatch.

### 2.2 Per-Actor Visual Containment (`isolated_style`)

Actors mounted in static layout slots may opt into `isolated_style`:

- Wraps the actor's slot root with `contain: layout style paint;` and scopes all of the actor's rules to its slot (`[data-wodget-slot="<slot>"]`), preventing style bleed into sibling actors.
- **Declarative Shadow DOM deferral:** Full Shadow DOM isolation (`<template shadowrootmode="open">`) is intentionally deferred until after Stage 7C/7D (`dom_broker` and `broker_adopt_subtree` Verus proofs), avoiding shadow-root traversal complexity in `stream-swap.mjs` and ownership tracking while still delivering practical slot-level containment today.

### 2.3 Typed Design Tokens and Static CSS Security Admission

- **Typed `tokens { ... }` block:** Declares light/dark color, spacing, and typography custom properties (`--bg`, `--surface`, `--text`, `--accent`, etc.) with statically parsed opaque RGB/hex values for both color schemes. Token declarations participate in the same unified custom-property model as ordinary/scoped `style {}` declarations and typed `@parameter`s (enforcing `translate` Z-component restrictions, transitive `@parameter` terminal-property policies, and rejecting `@parameter` redefinitions in light or dark tokens). Typed `@parameter` declarations are top-level global only and rejected inside `@media`, `@container`, mixed `@media`/`@container` nesting, `@keyframes`, and scoped/actor blocks.
- **Static CSS admission (`--strict-css`, opt-in initially):**
  - Rejects attribute-value exfiltration selectors (e.g., `input[value^="a"]`, `[data-secret*="x"]`).
  - Rejects `url(...)` references to external unapproved origins (only bundled local assets or declared font pins are admitted).
  - Restricts `position: fixed` and arbitrary `z-index` layering to explicitly declared `<actor-slot name="..." overlay="true" />` slots (with multi-surface actors permitted only when every targeted slot is declared `overlay="true"`) or positive top-level native `dialog` / `[popover]` (`[popover]`, `[popover="auto"|"manual"|"hint"]`, admitted through the regular CSS selector grammar across global, scoped, and isolated styles) target selectors so a confined actor cannot visually cover or impersonate a sibling actor. Evaluates both all custom property definitions and any `var(--name, fallback)` fallbacks fail-closed.
  - Admits safe `@keyframes`, CSS `transition`, `@container` queries, and CSS logical properties (`margin-inline`, `padding-block`, `inset-inline`).

---

## 3. Part B — Multi-Locale i18n and l10n

Wodget already provides deterministic, pinned formatting and pluralization (`format_integer`, `format_decimal`, `format_currency`, `format_percent`, `format_bytes`, `format_date`, `format_time`, `format_instant`, `format_elapsed`, `format_relative_day`, `plural`) backed by `Policy { locale, zones }`. This extension builds full multi-language application support on top of that foundation.

### 3.1 Compile-Time Checked Message Catalogs

Applications declare typed message catalogs (inline `messages` or external JSON/FTL files inside the project root):

```json
{
  "locale": "en-US",
  "direction": "ltr",
  "messages": {
    "invoice.title": "Invoice {id}",
    "invoice.due": "{count, plural, one {# item due: {amount}} other {# items due: {amount}}}"
  }
}
```

Usage in `.wodget` views and pure expressions:

```wodget
<h1>{t("invoice.title", { id: invoice.number })}</h1>
<p>{t("invoice.due", { count: invoice.count, amount: format_currency(invoice.total, CurrencyCode.USD) })}</p>
```

#### Compile-Time Guarantees
1. **Key completeness:** Every key referenced by `t("...")` must exist in every declared locale catalog (`I18N_MISSING_KEY` error — zero silent raw-key fallback in production builds).
2. **Placeholder type checking:** Named interpolation parameters and plural selectors are statically type-checked against the message template (`I18N_PLACEHOLDER_MISMATCH`).
3. **Flow-contract transparency:** `t(key, args)` is a pure expression whose output depends on all interpolated `args` (and the active locale), so `forbid` and `allow_only` taint propagates cleanly through translated strings.

### 3.2 Multi-Locale Bundles, Explicit SSR Binding, and RTL

- **Policy extension (additive):** `Policy` accepts an optional `locales: Vec<String>` (defaulting to `[policy.locale]`). The compiler builds one immutable, content-addressed static formatting + message asset per declared locale (zero unused-locale bloat on the client).
- **Explicit locale input (no ambient `navigator.language`):** SSR accepts an explicit `locale` parameter (chosen by the host server from user preference or `Accept-Language` intersected with the app's admitted `locales`), records the exact chosen locale and catalog digest in the SSR hydration envelope, and hydrates the client with that exact locale so SSR and client text are byte-identical.
- **Automatic `lang`, `dir`, and bidi isolation:**
  - Sets `<html lang="..." dir="ltr|rtl">` automatically from the active locale metadata.
  - Emits `<bdi>` around dynamic user-data interpolations inside mixed-direction translated sentences.
  - Provides an opt-in linter rule (`CSS_PHYSICAL_PROPERTY`) recommending CSS logical properties (`margin-inline-start` over `margin-left`) whenever an RTL locale is declared.

---

## 4. Part C — Accessibility (a11y) and 3-Tier WCAG 2.2 AA Ledger

Wodget's closed DOM/ARIA vocabulary (`crates/wodget-dom-vocab`), static view AST, and typed design tokens enable compile-time accessibility checks across **every view branch** (including error, loading, and empty states).

### 4.1 Tier 1 — Statically Enforced Checks (`wodget check --a11y-report` / `--require-wcag-aa`)

Diagnostics map directly to WCAG 2.1/2.2 Success Criteria (warnings by default for backwards compatibility; hard compile errors under `--require-wcag-aa`):

| Rule Code | WCAG 2.2 SC | Static Check | Quick Fix (`wodget lsp` / `mcp`) |
|---|---|---|---|
| `A11Y_IMG_ALT` | 1.1.1 (A) | `<img>` must declare `alt` or explicit decorative mark (`alt=""` + `aria-hidden="true"`). | Insert `alt=""` or prompt for label. |
| `A11Y_SVG_LABEL` | 1.1.1 (A) | `<svg>` must declare `aria-label`/`<title>` or `aria-hidden="true"`. | Add `aria-hidden="true"` for icon SVGs. |
| `A11Y_CONTROL_LABEL` | 1.3.1, 3.3.2, 4.1.2 (A) | `<input>`, `<select>`, `<textarea>` must associate with a non-empty `<label for>` (scoped strictly to emitted `localId` boundaries across components, fragments, and `#each` rows, across every reachable branch, excluding hidden/decorative-only subtrees), wrap in a non-empty `<label>` (without counting the wrapped control's own value/placeholder), or set non-empty `aria-label`/resolved `aria-labelledby`. Dynamic runtime names are reported honestly as `unresolved` in Tier 1 & Tier 3 rather than silently passing. | Insert `<label>` or `aria-label`. |
| `A11Y_INTERACTIVE_NAME` | 2.4.4, 4.1.2 (A) | `<button>` and `<a>` must have statically non-empty text, `aria-label`, resolved `aria-labelledby` targets, or labeled child; known reachable empty names fail and unknown runtime expressions report `unresolved` in Tier 1 & Tier 3 `unresolved_names`. | Add `aria-label`. |
| `A11Y_TABLE_HEADER` | 1.3.1 (A) | Data `<table>` must include `<th>` with valid `scope`. | Add `<thead>` / `scope="col"`. |
| `A11Y_HEADING_ORDER` | 1.3.1 (A) | Composed document-order heading hierarchy (resolving `<actor-slot />` surfaces in place and repeated `#each` iterations via finite fixpoint) must not skip levels (e.g., `<h1>` directly to `<h4>`). | Adjust heading tag level. |
| `A11Y_CLICKABLE_NON_INTERACTIVE` | 2.1.1, 4.1.2 (A) | Non-interactive elements with `on:click` require native `<button>`/`<a>` or interactive role + reachable keyboard focus + polarity-, source-, and effect-verified Enter/Space keyboard activation (or verified managed composite DOM focus movement / dynamic `aria-activedescendant` Arrow updates; no unconditional composite-role exemptions). | Convert to `<button type="button">` or add keyboard activation. |
| `A11Y_POSITIVE_TABINDEX` | 2.4.3 (A) | Reject `tabindex > 0`. | Change to `tabindex="0"` or remove. |
| `A11Y_ARIA_VOCAB` | 4.1.2 (A) | Validate `role` and `aria-*` names/values per tag against `crates/wodget-dom-vocab` (no conflicting native semantics). | Fix or remove invalid ARIA attribute. |
| `A11Y_PAGE_METADATA` | 2.4.1, 2.4.2, 3.1.1 (A) | Require app title, `<html lang>`, and `<main>` landmark. | Add `<main>` wrapper / title. |
| `A11Y_TOKEN_CONTRAST` | 1.4.3, 1.4.11 (AA) | Evaluates UTF-8-safe parsed `var(...)` references across real emitted selectors, specificity, source order, two-layer `:root` vs `<body>` inheritance, DOM-stack scoping, and split fg/bg rules using memoized and work-budgeted conditional resolution; enforces `>= 4.5:1` normal text / `>= 3.0:1` large text & UI borders, recording ambiguous conditional, over-budget, or non-opaque combinations honestly as `unresolved` in Tier 3. | Suggest nearest compliant token. |

### 4.2 Tier 2 — Automated Headless Chromium Layout Checks

Layout- and geometry-dependent WCAG criteria run in the real-Chromium harness (never claimed from static AST checks alone). Each Tier 2 check reports an explicit status (`pass | fail | partial | unresolved | not_run`) with `scope` and `conditions` metadata, and the aggregate Tier 2 status never reports `"pass"` when any check is `fail`, `unresolved`, `partial`, or `not_run`:

- **1.4.4 Resize Text (200%)**, **Viewport/DPR Emulation**, and **1.4.10 Reflow (320px CSS width):** Verified separately against an independent 100% (`1280×800@1x`) baseline captured before switching conditions: (1) root text scaling (`html.style.fontSize = '200%'`) measuring actual rendered text & control font scaling per element (with no auto-scaled shortcut, so fixed-pixel text or unchanged controls fail) alongside clipping, lost content, horizontal overflow, and overlapping/obscured/unreachable controls; (2) `640×400 @ deviceScaleFactor=2` viewport/DPR emulation switched dynamically via CDP to check layout integrity, honestly labeled `partial` (never `pass`) because CDP does not expose native browser page zoom (real browser page zoom requires Tier 3 manual verification); and (3) 320px CSS viewport reflow (`320×720@1x`).
- **1.4.3 Computed Contrast:** Comprehensive `TreeWalker(SHOW_TEXT)` + form control value traversal with exact nested stacking-group opacity compositing (applying each opacity group boundary once to both background and foreground text samples, transparently excluding disabled incidental controls per WCAG 1.4.3); reports gradients/images, CSS filters, `mix-blend-mode`, `backdrop-filter`, `background-blend-mode`, and transparent roots honestly as `unresolved` (never assumes white) and reports failing text contrasts honestly as `fail`.
- **2.4.7 Focus Visible** and **2.4.11 Focus Not Obscured:** Verified separately via real CDP `Tab` sweeps across all visible tabbable controls (beyond 6 stops, reporting coverage ratio and `partial` if capped) — comparing genuine unfocused baselines against focused computed styles (rejecting unchanged permanent outlines and transparent/invisible indicators) and checking `elementFromPoint` unobscured geometry separately.
- **2.5.8 Target Size (Minimum 24×24 CSS px, WCAG 2.2 AA):** Evaluates the full visible interactive control population (determined via rendered geometry and computed styles, including `position: fixed` controls — never excluding via `offsetParent === null`) against 24×24 CSS px or the WCAG 2.5.8 spacing rule via `getBoundingClientRect()`.
- **4.1.3 Status Messages:** Triggers real status-changing app actions to verify live-region DOM mutation without focus shift; explicitly records assistive-technology speech verification as Tier 3 human review (`partial`).

### 4.3 Tier 3 — Scoped Human-Review Manifest (`wcag-ledger.json`)

Running `wodget check --a11y-report <path>` (or `compile`, `compile-web`, `compile-wasm`, `compile-wasm-embed`, `--target=wasm providers-compile`) emits a machine-readable JSON ledger finalized for the requested strictness (`severity: "error"` on genuine violations when `--require-wcag-aa` is set, `"warning"` in default mode; written before rejection and before publishing output directories, with unresolved-only rules remaining `status: "unresolved"` and `tier1_static.passed = false` without triggering a `"0 violation(s)"` failure) containing:
1. All **Tier 1 static checks** (pass/fail/unresolved across all branches, with rule-to-WCAG mapping),
2. Optional **Tier 2 Chromium layout results** (when executed via the browser test runner), and
3. A **Tier 3 human-review checklist** enumerating the app's actual `alt` texts, composed-order headings, link labels, error copy, composite widgets, unresolved static contrast items, and unresolved dynamic accessible names (`unresolved_names`) so manual WCAG/accessibility audits inspect what still requires human judgment (meaningful copy, screen-reader AT announcements, native browser page zoom, complex dynamic keyboard handlers, and visual/cognitive checks).

### 4.4 Built-In Accessible Composite Primitives

To avoid forcing app authors to hand-roll fragile keyboard/focus state machines across isolated actor slots, Wodget provides a small set of standard accessible primitives built on native browser top-layer APIs (`<dialog>`, Popover API, `inert`):

- **`<Dialog>` / `<Drawer>`**: Native modal `<dialog>`, automatic focus trap, `Escape` dismissal, and return-focus-on-close.
- **`<Menu>`, `<Combobox>`, `<Tabs>`, `<Accordion>`, `<TreeView>`**: Logical state (`open`, `active_id`, `selected_id`) lives in pure actor state; the runtime/shell provides mechanical roving `tabindex`, Arrow/Home/End/Escape navigation, typeahead, and synchronized `aria-expanded` / `aria-controls` / `aria-activedescendant`.
- **`<LiveAnnouncer>`**: Layout-owned `aria-live="polite" | "assertive"` sink for status/error announcements, gated cleanly behind `HydrationGate === Live`.

---

## 5. Acceptance Criteria

- **Scoped CSS:** Zero cross-actor style bleed in multi-actor Chromium tests; identical SSR and hydrated computed styles; `--strict-css` rejects attribute exfiltration selectors and unapproved external `url(...)`.
- **i18n:** Missing keys and mismatched placeholder types fail at compile time; SSR and client hydrate identically for both LTR (`en-US`) and RTL (`ar-SA`) locales; flow-contract tests confirm interpolated secret taint propagates through `t(...)`.
- **WCAG & primitives:** Every Tier 1 rule has positive + negative unit tests and `wodget lsp`/`mcp` quick fixes; Tier 2 Chromium suite validates 200% zoom, 320px reflow, 24×24px targets, and focus visibility on `examples/crm` and `examples/document-editor`; all accessible primitives respect `HydrationGate` and `AI-03` ownership.
