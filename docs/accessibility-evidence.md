# CSS and accessibility evidence for C2 and C3

**C2/C3 transfer supplement.** The [native picker](t2-selection.md)
and [local operation](t5-t7-transfer.md) tests cover trusted keyboard
activation, pre-adoption input, focus, status, control availability
and removal. Editor hover explains opaque local references. CLI and
MCP expose approval requirements without a browser. Screen reader,
platform dialog and download behavior still need human assessment.

The [C1 integration review](css-wcag-integration.md) describes the language
features. This ledger separates compiler results, Chromium observations and
work that still requires a person. It does not establish WCAG conformance.

## Static checks and author feedback

Run this from the repository root to review the three L2 workflows together.

```sh
cargo run --locked -- check fixtures/language/workflows/app.wodget fixtures/language/workflows/policy.json --strict-css --require-wcag-aa --a11y-report=target/sales-wcag.json
```

The same flags apply to `compile`, `compile-web`, `compile-web-static`,
`compile-wasm`, `compile-wasm-embed` and the WASM provider build.
A report alone leaves warnings as warnings. The AA gate makes static
violations errors. Keep the report outside the bundle directory, for example
`reports/site.json` alongside `site/`. Compile commands reject overlapping
destinations before writing either output. When a ledger is available, the
CLI writes it before refusing publication. Earlier errors such as failed linking can prevent
analysis. Never treat an absent report as a pass.

[The protocol regression](../tests/cli_lsp_mcp.rs) compares a failing CLI
ledger with an LSP request and MCP diagnosis, checks UTF-16 position mapping,
previews a literal tabindex correction and checks that the strict request
does not affect ordinary diagnosis. It also checks that LSP refuses a
report after a missed edit and uses the unsaved buffer after resynchronization.
The editor checks strict CSS on the linked program even when type checking
fails. Unrelated drafts keep their diagnostics without suppressing the
entry's ledger. The regression includes an imported `input.ifc` with a
tabindex at exactly the same offset as a different control in the entry.
[Editor usage](editor-integration.md#accessibility-review)
lists the options. Suggestions for labels, reading order, alternative text,
contrast and semantics need author judgment. A tool must not invent copy,
hide meaningful content or grant overlay authority to make a warning disappear.

## Measured browser scope

[The matrix](../crates/wodget-ssr/tests/support/accessibility.rs) runs two
fixtures on Web/SES and the shared VM, immediate isolation and staged 6C.
Each WASM mode runs as a fresh mount and with SSR. The hydrated cases also
inspect first paint with the bootstrap disabled. These checks use Chromium
and local synthetic inputs.

| Scope | Observation required |
| --- | --- |
| [Two actors and an overlay](../fixtures/language/workflows/scoped.wodget) | Both actors use the same class with distinct computed backgrounds and white text. The panel stays fixed. Removing the explicit overlay grant must fail strict CSS. |
| Narrow layout and enlargement | At 320 CSS pixels, check both fixtures for horizontal overflow and clipped controls. Repeat keyboard workflows with doubled text. Check focus outlines, viewport bounds and hit testing at nine points per focused control. At 2× Chromium page scale, check the focused overlay button again and activate it. |
| [L2 sales desk](../fixtures/language/workflows/app.wodget) | Tab to search, filter to Aster, activate the win action, inspect the regrouped totals, reach both invoice controls and save the receipt. Check computed accessible names and text in the Chromium accessibility tree. |
| [Hydration](../crates/wodget-ssr/tests/css_wcag_ssr_browser.rs) | Check computed styles, confirmation and rejection, actor fallback, sibling order and disposal on both isolated protocols. Observe actual insertions, including transient nodes, and require each post-confirmation update once. |
| [Deferred writes](../crates/wodget-ssr/tests/support/live-writes.js) | Run the staged command and queue sources against a connected DOM. Rapid role and text changes publish only final values. Check rollback, disposal and identical writes. This focused test supplies its own surrounding host. |
| [Web examples](../tests/css_wcag_browser.rs) | Exercise focus, computed contrast, zoom and resize controls, CRM and document editor reflow baselines, keyboard interaction, live regions and deep trees. Baseline checks can retain known defects. |

The [Chromium CI job](../.github/workflows/ci.yml) builds both matching
actor/broker pairs and runs the language, CSS and SSR suites. Compiler-only
reports keep browser results at `not_run`. Never promote the results for a
fixture to an unrelated application.

## Human review still open

The accessibility tree exposes browser semantics. Speech, timing,
comprehensibility and practical keyboard use with assistive technology need
separate observation. Record the application revision, OS, browser, assistive
technology and version, zoom, input mode, observed output and reviewer for
each result. Record any failures before changing a row.

| Task | Expected observation | Status |
| --- | --- | --- |
| Sales list | Find the search field by name, hear the updated match count once, change Aster's stage and locate the next action without losing context. | Open |
| Invoice | Hear the date and currency conventions, enter an invalid date and amount, recover without losing the draft and hear one correct receipt. | Open |
| Grouped report | Read the updated group labels and numbers in document order, skip decorative bars, and locate the Markdown source. | Open |
| Replay and fallback | Check polite and assertive delivery during adoption, rejection and fallback with a real screen reader. No stale or duplicate messages. | Open |
| Component library | Check focus return, typeahead, expanded state and announcements for each primitive with keyboard and assistive technology. | Open |

Safari, Firefox and Opera qualification remains in [B3](language-stability-plan.md#b-6c-portability-and-backend-retention).
