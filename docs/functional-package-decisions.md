# Collections, syntax and offline packages

[Language stability plan](language-stability-plan.md) · [Runtime conformance](language-conformance.md)

## F1 existing operations

Keep the seven existing spellings. The [shared cases](../fixtures/language/bounds/cases.json)
check results, errors and direct reads. The browser driver checks action rollback
on failure across Web and all three WASM modes with and without hydration.

| Operation | Contract and decision |
| --- | --- |
| `take`, `drop` | Nonnegative integral counts within the operation limit. Overshooting the input yields all or none, respectively. Negative and fractional counts fail with `VALUE_REJECTED`. |
| `distinct_by` | Retain the first item for each key in encounter order. Decline `unique_by` because the same semantics need only one spelling. A requirement to reject duplicates would need a separate contract. |
| `zip_with` | Equal lengths only. Reject a shorter left or right side before running a callback. Defer shortest-list `zip` because silent truncation can lose sales rows and neither workflow needs it. |
| `fold` | Start at the seed, process left to right and return the seed on empty input. |
| `map_indexed` | Pass the element and its zero-based index. Preserve order. |
| `flatten` | Remove one level in row order. Empty rows add nothing. Check the length before allocating and validate the typed result, even when only its length is observed. |

Empty list operations return an empty list except for seeded reduction. At
1,001 flattened items the default limit rejects and the raised limit accepts.
The VM now uses the Web error category for unequal zip and the same typed
result budget for flatten. The WIR reader retains the plain operation spelling.

The legacy CRM `app.js` baseline changes at 17 calls to `flatten`. The Web
emitter checks each result with `api.foldCheck` and interns its list type.
This also changes the board actor's type table and references to its entries.
The CRM example and its policy are unchanged. The isolated compiler build
copies and hashes the pinned Markdown module used by `include_bytes!`.

## F2 syntax trials

**Shallow record updates and expression-local bindings are implemented.**
See [current semantics and examples](functional-language.md#local-expressions).
Leave the other three forms out of the first release proposal. The executable
[trial](../tests/language_prototypes.rs) is test-only. It extracts the actual
[Deal](../fixtures/language/workflows/app.wodget) and
[Card](../examples/crm-board/app.wodget) declarations, rewrites ten expressions
and compiles both sets of ordinary Wodget functions through Web and WASM.
Run `cargo test --locked --test language_prototypes` for the original comparison
and `cargo test --locked --test functional_language` for the selected syntax.

The table shows the proposed single-line formatter output. Each cell is a
separate function body. `row` denotes a typed parameter, `rows` a list,
`found` an option and `labelOf` the named unary projection for that schema.

| Trial | Sales desk | CRM board |
| --- | --- | --- |
| Record copy | `row with { stage: "Won" }` | `row with { stage: to }` |
| Local label used twice | `let label = lower_ascii(row.name) in if label == "" then "Unnamed" else label` | `let label = lower_ascii(row.created_by) in if label == "" then "Unknown owner" else label` |
| Named callback | `map(rows, labelOf)` | `map(rows, labelOf)` |
| Search | `row.name \|> lower_ascii() \|> contains("a")` | `text(row.id) \|> lower_ascii() \|> contains("a")` |
| Optional field | `match (found) { Some({ name }) => name; None => ""; }` | `match (found) { Some({ created_by }) => created_by; None => ""; }` |

**Lowering and diagnostics.** The lab deliberately recognizes only isolated
function bodies, single-field updates, closed text helpers, unary callbacks,
simple call stages and single-field projections. Compiler checks and formatter
round trips run on the expansions. The following rules specify how a future
parser should generalize them and map errors to the original source.

- **Copy.** Bind tighter than arithmetic and below calls and field access.
  Evaluate the base once, then replacements once in written order in the
  outer scope. The base fixes the nominal record and field types. Reject a
  patch, unknown field or duplicate at the base, key or second key. Highlight
  a bad replacement at its value. Construct a whole record retaining all
  other fields. A `patch<T>` carries selected changes and cannot substitute.
  The CRM update avoids repeating nine untouched fields.
- **Local.** Lowest precedence, body extends right. Only `let IDENT =`
  introduces a binding. `let(x)` stays a call. Infer from the initializer
  without the new name in scope, evaluate once and expose its immutable
  value only in the body. Reject shadowing at the binder and ambiguous
  initializers at the initializer. The implementation uses the existing
  typed let construction. The trial uses a closed helper with one
  text parameter so duplicated uses cannot rerun the initializer.
- **Named callback.** Resolve a bare function only in an expected callback
  position. Infer parameter and return types from the collection and
  signature. Expand to a fresh unary lambda with one call per element.
  Report ambiguity or arity at the name. Defer because implicit resolution
  overlaps ordinary values and the explicit lambda is short.
- **Pipeline.** Left associative, below binary operators and above local
  binding. Evaluate the left side once as argument one, then the written
  arguments left to right. Ordinary call inference and scope apply. Mark
  a missing call at the stage and a type mismatch at the incompatible
  argument. Defer until multi-stage examples justify another call grammar.
- **Pattern.** Same precedence as match. Evaluate the subject once, project
  fields only on the selected arm and infer their types from the payload.
  Names end at the arm boundary. Reject duplicate or missing keys at the
  offending key. A single projection already works with `Some(row) => row.name`.
  Defer the additional binder and exhaustiveness rules.

## P2 offline standard packages

The first catalog entry is `std/markdown` version `1.0.0`. The
[fixture](../fixtures/language/stdlib/app.wodget) imports the package before
`app`, then names `markdown.parse_document` in both `uses` and a resource.
The [policy](../fixtures/language/stdlib/policy.json) explicitly grants
`markdown_parse_document` to `main`. The resolver generates closed records,
query declarations, binding metadata and local approval from the existing
[contract](../src/providers/neutral/doc_markdown.rs). It adds no actor grants.

```sh
cargo run --locked -- compile-wasm-embed fixtures/language/stdlib/app.wodget fixtures/language/stdlib/policy.json dist-stdlib --profile=web-uix-1 --std-manifest=fixtures/language/stdlib/manifest.json
```

Supply the matching normal runtime pair as for any embed. The host registers
the [pinned WASM](../stdlib/markdown/1.0.0/doc_markdown_v1.wasm) at mount.
The [browser fixture](../crates/wodget-ssr/tests/support/stdlib.html) demonstrates
local delivery. The host loads the artifact. The package has no network,
clock, credential, storage or DOM imports.

| Qualified query | Policy operation | ABI ID |
| --- | --- | --- |
| `markdown.parse_document` | `markdown_parse_document` | 0 |
| `markdown.export_document` | `markdown_export_document` | 1 |
| `markdown.normalize_command` | `markdown_normalize_command` | 2 |
| `markdown.validate_range` | `markdown_validate_range` | 3 |
| `charts.sankey` | `charts_sankey` | 0 |

**Resolution rules**

1. The [manifest](../fixtures/language/stdlib/manifest.json) is closed JSON,
   at most 16 KiB. Schema 1 requires an array of exact `name`, `version`
   and lowercase `sha256` pins. The compiler accepts only the built-in
   catalog. No paths, aliases, ranges, network, environment search,
   transitive dependencies or project-supplied approvals participate.
2. Entry-only `use std/markdown;` and `use std/charts;` select namespaces.
   Each may appear once, in either order, before `app`. The import set
   and manifest must agree. The empty set follows ordinary compilation with
   no package payload. Each imported namespace reserves its name, the
   corresponding underscore prefix and contract type names. Use contiguous
   qualified names such as `markdown.parse_document` and `charts.sankey`.
   The same-width internal spelling preserves subsequent diagnostic ranges.
   After linking, only queries referenced by the actor's resources and
   actions retain runtime grants. Each needs both an explicit actor use
   and a policy grant. Unused imports still undergo pin and module checks.
3. Rehash the toolchain artifact, validate WASM, reject imports and starts,
   then require local-only query contracts with positive byte, node, depth
   and list limits no higher than the built-in ceilings. Use the ordinary
   neutral and flow checks. The host must match the approved module digest.
4. Work bounds depend on the exact reviewed implementation. The ABI caps
   input at 1 MiB and output at 2 MiB. The Markdown engine caps source and
   exported text at 262,144 bytes, blocks at 2,048, inlines per block and
   list items at 512, tables at 256 by 32 and warnings at 64. A zero-import
   check alone cannot bound arbitrary code. A new implementation needs
   fresh review, a new pin and budget tests. No instruction metering or
   termination proof is claimed.

**Failures** include `STD_MANIFEST` for missing or malformed selection,
`STD_USE`, `STD_PACKAGE`, `STD_DUPLICATE` and `STD_SELECTION` for the
prelude and dependency set, `STD_VERSION` or `STD_DIGEST` for incompatible
pins, `STD_EXPORT`, `STD_COLLISION` and `STD_GRANT` for declaration issues,
and `STD_WASM`, `STD_IMPORTS`, `STD_START`, `STD_SCHEMA`, `STD_CONFINEMENT`
or `STD_ADMISSION` for rejected toolchain material. `STD_TARGET` rejects
unsupported targets or mixed manual provider flags. Validation is mandatory.
[The P3 examples](standard-package-examples.md) exercise both packages.
Sankey is the only chart export in version 1.0.1.

### Evidence

The Rust tests in [stdlib.rs](../tests/stdlib.rs) exercise selection,
diagnostics, formatting, editor hints, explicit grants and emitted routes.
The resolver unit test also inspects valid modules with an import or start
section and malformed bytes. In the release-mode conformance suite Chromium
mounted the staged embed, displayed a heading count of one and rejected
1 MiB plus one byte at the ABI, 262,145 source bytes, 2,049 blocks and
an expansion over 2 MiB of output.

Two local builds of the sales workflow, one ordinary and one with an empty
manifest, produced eight identical emitted files by SHA-256. The package
fixture's fetch profile reported `applicable_conditional` under W-A1 through
W-A5. This is C1 test evidence. No new proof was performed.
