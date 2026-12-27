# Static layout slots, multi-surface actors, and headless actors

[`app.wodget`](app.wodget) demonstrates Wodget's static layout shell,
multi-surface actors, and zero-DOM headless actors working together under a
least-privilege [`policy.json`](policy.json) and a
[`flow.contract.json`](flow.contract.json).

- **Static layout skeleton (`layout workspace { ... }`)**: Defines the page
  chrome (`<header>`, two-column workspace grid, and `<footer>`) with three
  named `<actor-slot>` attachment points: `topbar_controls`,
  `triage_workbench`, and `public_bulletin`. The skeleton carries no
  expressions, scripts, or inline handlers and can flush immediately on SSR
  Chunk 1.
- **Multi-surface actor (`actor triage`)**: Declares two named surfaces —
  `view in topbar_controls` (live draft severity badge and quick reset in the
  top header) and `view in triage_workbench` (triage controls in the sidebar) —
  sharing one local state and isolation boundary without cross-actor plumbing.
- **Isolated peer actor (`actor public_screen`)**: Owns `view in public_bulletin`
  and reads only the shared `bulletin` store. It has no access to `triage`'s
  draft state or `internal_note`.
- **Headless actor (`headless actor audit_digest`)**: Declares zero DOM views
  while reading `bulletin` and computing derived audit summaries.
- **Flow contract (`flow.contract.json`)**: Forbids anything depending on the
  user input `actor:triage/internal_note` (declared inside `view in triage_workbench`)
  from reaching `post_bulletin`.

Check the program with its flow contract:

```text
cargo run --locked -- --flow-contract=examples/layout-slots/flow.contract.json check examples/layout-slots/app.wodget examples/layout-slots/policy.json
```

Compile to WebAssembly (`WIR1` v11 + `manifest.json` `surfaces` & `layout_tree`,
`0 B app.js`, `0 B ses.js`):

```text
cargo run --locked -- --flow-contract=examples/layout-slots/flow.contract.json compile-wasm examples/layout-slots/app.wodget examples/layout-slots/policy.json out/layout-slots
```

In a copy (or in the Playground), try changing `publish()` to pass
`internal_note` to `post_bulletin(...)` — the compiler traverses every
`view in <slot>` surface and rejects the change with `FLOW_CONTRACT_VIOLATION`.
