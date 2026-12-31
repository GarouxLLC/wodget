# Offline editor and Sankey Studio

Both [package imports](functional-package-decisions.md#p2-offline-standard-packages)
select local, bounded queries. An import supplies the declarations and
binding metadata. The policy must still grant each operation to its actor.
The [combined entry](../fixtures/language/stdlib/combined.wodget) shows both
namespaces in one application.

## Build the examples

From the repository root, set `RUNTIME` to the directory containing a
matching [staged actor and broker pair](developers/building.md). These
commands use the complete value profile and opt into the static checks.

```sh
cargo run --locked -- compile-wasm-embed examples/uix-document-editor.std.wodget examples/uix-document-editor-policy.std.json dist-editor --profile=web-uix-1 --value-profile=complete --runtime-dir="$RUNTIME" --std-manifest=examples/uix-document-editor.std.json --strict-css --require-wcag-aa
cargo run --locked -- compile-wasm-embed examples/sankey-wasm-layout/app.std.wodget examples/sankey-wasm-layout/policy.std.json dist-sankey --profile=web-uix-1 --value-profile=complete --runtime-dir="$RUNTIME" --std-manifest=examples/sankey-wasm-layout/app.std.json --strict-css --require-wcag-aa
```

| Example | Explicit authority | Local inputs and work |
| --- | --- | --- |
| [Document editor](../examples/uix-document-editor.std.wodget) | [Policy](../examples/uix-document-editor-policy.std.json) grants `editor`, `markdown_parse_document`, `markdown_export_document` and `markdown_normalize_command`. | Parse a synthetic draft, edit it through the existing document host, apply a heading and export Markdown. |
| [Sankey Studio](../examples/sankey-wasm-layout/app.std.wodget) | [Policy](../examples/sankey-wasm-layout/policy.std.json) grants only `charts_sankey`. | Six graphs from [the existing synthetic scenarios](../examples/sankey-wasm-layout/scenarios.json) are local literals. Select datasets, switch scenarios and change layout iterations without a gateway. |

Serve the embed files and the selected [Markdown](../stdlib/markdown/1.0.0/README.md)
or [Sankey](../stdlib/charts/1.0.1/README.md) module from the same local
origin. Register the module URL, binding ID and operation IDs in the host's
`mount` options. The [executable host fixture](../crates/wodget-ssr/tests/support/packages.html)
shows both registrations and how to hydrate an SSR snapshot. No network
loader, signing secret or provider JSON is needed for either local query.

| Target | Result |
| --- | --- |
| Staged 6C, immediate isolation and shared WASM | Chromium exercised both examples through an embed, with client rendering and with strict hydration. Use the matching runtime pair for each shell. |
| Web/SES or standalone WASM with `--std-manifest` | The CLI rejects the build with `STD_TARGET`. Existing explicitly bound programs retain their original support. |
| Source-only checks without package inputs | `STD_MANIFEST` indicates that the entry requires a manifest. Formatter and editor hints do not load or authorize providers. |

## Bounds and comparison

The shared ABI permits 1 MiB of input and 2 MiB of output. The Sankey
implementation caps graphs at 500 nodes, 2,000 links, 16 stages and 64
iterations. The effective value profile and provider budgets also apply.
The [engine tests](../crates/layout-capabilities/sankey/tests/sankey_tests.rs)
cover invalid inputs, cycles, numerical behavior and work bounds.
No other chart operation is in this catalog.

The [comparison helper](../tests/support/package_examples.rs) takes the
record declarations, operation signatures and neutral provider mappings
from the [explicit editor](../examples/uix-document-editor.wodget) and
[explicit Sankey app](../examples/sankey-wasm-layout/app.wodget). It keeps
the package examples' local data and operation names on both sides. This
isolates the binding choice from the original apps' network loaders.

| Staged embed | Explicit app bytes | Package app bytes | WIR included | Selected WASM module |
| --- | ---: | ---: | ---: | ---: |
| Editor | 161,302 | 161,302 | 5,646 | 103,402 |
| Sankey | 195,362 | 195,362 | 52,153 | 49,668 |

The [Rust test](../tests/stdlib.rs) counts uncompressed application files
before attaching the common runtime pair. It excludes build reports and
`modules.json`. The host serves the selected provider separately. An empty
manifest preserves the ordinary workflow's emitted shell, manifest, WIR,
binary and text files. Unused imports and unused query grants emit no
routes or approved capabilities and preserve the shell and WIR. The
compiler itself contains both catalog artifacts.

Approvals and flow nodes and rules matched. A deliberate prohibition on
parsed data reaching export failed in both editor builds. The prohibition
on layout results feeding the next layout input passed in both chart
builds. Both package examples report `applicable_conditional` for the WASM
fetch profile, subject to W-A1 through W-A5. This is C1 test evidence.

The [browser matrix](../crates/wodget-ssr/tests/support/language_browser.rs)
covers 36 combinations across two apps, two binding styles, three shells and
three startup paths. Client rendering and deferred SSR each execute the
initial query once in Chromium. For replay, the [test host](../crates/wodget-ssr/tests/support/package_wasm.rs)
runs the pinned module on the server with Wasmi. Hydration must succeed
without fallback or another initial query in the browser.

The editor checks cover editing, exporting, keeping edits and confirming a
reset that clears undo history and stale output. The chart checks cover
distinct ledger button names, selection of the corresponding ribbon,
44 and 45 ribbons before and after scenario selection and matching path
geometry. Other browsers remain in the B3 workstream.
